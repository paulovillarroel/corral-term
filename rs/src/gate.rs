//! The gate before an agent's own shell command: what crate::outside records after a turn,
//! read before it runs. An agent can run R or Python in its own shell (`Rscript a.R`,
//! `python3 - <<'EOF'`) instead of through `corral eval`, and then the user's rules never
//! saw it: on a real project, an agent ran two scripts that connect to the database that
//! way, without asking, after many popups about the same credentials in the console.
//!
//! Each agent's hook before a shell command runs this (`corral _shell-check claude`):
//! Claude Code's and Codex's PreToolUse, Gemini CLI's BeforeTool, and Corral's opencode
//! plugin. It reads the R and Python code the command would run (crate::outside::planned):
//! each script it names, the code given with -e or -c, a here-document on its input, a
//! script the same command writes first. It judges that code as the balanced profile
//! judges a request (crate::risk), from the folder the command runs in. Only what asks
//! counts, and what you allowed in the console's session or for its project doesn't ask again:
//! the same rules, wherever the agent runs it. When something asks, the user decides in
//! Corral's popup, which says why; a refusal stops the command, and the agent hears why.
//!
//! It acts only in a herdr workspace with Corral's panes, where the user works with Corral,
//! and not with agents `on`, where nothing asks. Things a fresh process does to itself
//! don't ask (q(), rm(list = ls())). With no console session to tell what was there before
//! it, overwriting a file doesn't either. Everything else is left to the agent's own rules,
//! which still apply after a yes. It never fails the command for its own sake: with no
//! answer from herdr or no Corral session here, it says nothing and the command runs, as
//! it did before; outside.rs still records it after the turn.

use crate::env;
use crate::i18n::tr;
use crate::json::{obj, Value};
use std::io::Read;
use std::path::{Path, PathBuf};

/// The most of a hook's input read: a command is far less.
const INPUT_MOST: u64 = 1 << 20;
/// The largest script read; past it, the command is left to the agent's rules.
pub(crate) const SCRIPT_MOST: u64 = 1 << 20;

/// What the hook gets, as each agent sends it: the command, the folder, and the agent's
/// own words about it (Claude Code's and Gemini CLI's description).
#[derive(Debug, Default, PartialEq)]
struct Asked {
    command: String,
    cwd: Option<PathBuf>,
    purpose: Option<String>,
    /// The call's id in the agent's record, so that one stopped here isn't recorded as
    /// run after the turn (crate::outside).
    call: Option<String>,
}

/// The shell command in a hook's input, if the call is one.
fn asked(input: &Value) -> Option<Asked> {
    let tool = input.get("tool_name").str().unwrap_or("");
    if !matches!(tool, "Bash" | "run_shell_command" | "bash" | "shell" | "exec_command" | "local_shell") {
        return None;
    }
    let args = input.get("tool_input");
    let command = match args.get("command") {
        Value::Str(c) => c.clone(),
        // Codex gives some commands as their words.
        Value::Arr(words) => words.iter().filter_map(|w| w.str()).map(env::sh_quote).collect::<Vec<_>>().join(" "),
        _ => return None,
    };
    // The tool's own folder (opencode's workdir, Gemini CLI's dir_path), from the session's
    // when it is relative.
    let base = input.get("cwd").str().filter(|d| !d.is_empty()).map(PathBuf::from);
    let cwd = match [args.get("workdir").str(), args.get("dir_path").str()].into_iter().flatten().find(|d| !d.is_empty()) {
        Some(d) if Path::new(d).is_absolute() => Some(PathBuf::from(d)),
        Some(d) => base.as_ref().map(|b| b.join(d)),
        None => base,
    };
    let purpose = args.get("description").str().and_then(crate::eval::purpose_line);
    let call = input.get("tool_use_id").str().filter(|c| !c.is_empty()).map(String::from);
    Some(Asked { command, cwd, purpose, call })
}

/// What the agent hears when the command doesn't run, as its hook takes it.
fn denied(agent: &str, reason: &str) -> Value {
    match agent {
        "gemini" | "opencode" => obj(vec![("decision", "deny".into()), ("reason", reason.into())]),
        _ => obj(vec![("hookSpecificOutput", obj(vec![
            ("hookEventName", "PreToolUse".into()),
            ("permissionDecision", "deny".into()),
            ("permissionDecisionReason", reason.into()),
        ]))]),
    }
}

/// One script or piece of code the command runs, judged: what asks in it, named with
/// the script; what it does that doesn't ask; and what the popup shows of it.
#[derive(Default)]
pub(crate) struct Judged {
    pub(crate) asks: Vec<crate::risk::Reason>,
    pub(crate) quiet: Vec<crate::risk::Reason>,
    pub(crate) shown: Option<(String, String)>,
}

/// What asks in the code `plan` runs, from `folder`, where the agent works (scripts are
/// named from there, so that two load.R in two folders aren't the same). `since`: when the
/// console's session started, to tell a file that was there before it (None: no session,
/// and overwriting doesn't ask).
pub(crate) fn judge(plan: &crate::outside::Planned, folder: Option<&Path>, since: Option<f64>) -> Judged {
    let (code, shown) = match (&plan.code, &plan.file) {
        (Some(c), _) => (c.clone(), None),
        (None, Some(f)) => {
            let path = Path::new(f);
            let small = std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() <= SCRIPT_MOST);
            match small.then(|| std::fs::read_to_string(path).ok()).flatten() {
                Some(c) => (c.clone(), Some((f.clone(), c))),
                None => return Judged::default(),
            }
        }
        (None, None) => return Judged::default(),
    };
    let dir = plan.dir.as_deref().or(folder);
    let place = crate::risk::Place { folder: dir, since, functions: None };
    let name = plan.file.as_deref().map(|f| shown_name(f, folder.or(dir)));
    // A script file runs as a whole, as source() runs one: a function it only defines
    // counts when something calls it. Code given to the command is judged as a request.
    let reasons = crate::risk::with_scripts_read(|| match (&shown, &name) {
        (Some(_), Some(n)) => crate::risk::script_reasons(plan.lang, &code, place, n),
        _ => crate::risk::chunk_reasons(plan.lang, &code, place),
    }).0;
    let (found, quiet): (Vec<_>, Vec<_>) = reasons.into_iter().partition(|r| r.asks);
    let asks = found.into_iter()
        .filter(|r| !(since.is_none() && r.kind == "files"))
        // A fresh process ending or clearing itself (q(), sys.exit(), rm(list = ls())) is
        // nothing to ask about; stopping another one (os.kill) is.
        .filter_map(|r| if r.kind == "destroys" { crate::risk::keeping(r, |w| w.starts_with("os.kill")) } else { Some(r) })
        .map(|r| match &name {
            Some(n) => crate::risk::in_script(r, n),
            None => r,
        })
        .collect();
    Judged { asks, quiet, shown }
}

/// A script's path as the popup names it: from the folder the command runs in when it is
/// inside it, whole otherwise.
pub(crate) fn shown_name(file: &str, dir: Option<&Path>) -> String {
    dir.and_then(|d| Path::new(file).strip_prefix(d).ok()).map(|p| p.display().to_string()).unwrap_or_else(|| file.to_string())
}

pub fn run(args: &[String]) -> Result<(), String> {
    let agent = args.first().map(String::as_str).unwrap_or("claude");
    let mut text = String::new();
    let _ = std::io::stdin().take(INPUT_MOST).read_to_string(&mut text);
    let Ok(input) = crate::json::parse(&text) else { return Ok(()) };
    let Some(a) = asked(&input) else { return Ok(()) };
    // Most commands run no R or Python: they go at once, before anything asks herdr.
    let plans = crate::outside::planned(&a.command, a.cwd.as_deref());
    if plans.is_empty() {
        return Ok(());
    }
    // Only where the user works with Corral: an agent's pane in a workspace with its panes.
    if std::env::var("HERDR_PANE_ID").map_or(true, |p| p.is_empty()) {
        return Ok(());
    }
    let ws = env::current_workspace();
    let Ok(panes) = crate::herdr::panes(ws.as_deref()) else { return Ok(()) };
    if !crate::context::has_layout(&panes) {
        return Ok(());
    }
    if let Some(reply) = decide(agent, &a, &plans, ws.as_deref()) {
        println!("{}", reply.to_json());
    }
    Ok(())
}

/// The console of one language, as the gate reads it: its session's folder and meta.json,
/// and when it started.
struct Console {
    dir: Option<PathBuf>,
    meta: Option<Value>,
    since: Option<f64>,
}

fn console_of(lang: &str, ws: Option<&str>) -> Console {
    let meta = crate::console::session(lang, ws).ok().map(|(_, s)| s);
    let dir = meta.as_ref().and_then(|s| s.get("dir").str()).map(PathBuf::from);
    let since = meta.as_ref().and_then(|s| s.get("started").num());
    Console { dir, meta, since }
}

/// The gate's decision on a command that runs R or Python: None lets it run (nothing asks,
/// or the user said yes), Some is the hook's reply that stops it. Each piece of code is
/// judged with its own language's console: its rules, its start and what it allows.
fn decide(agent: &str, a: &Asked, plans: &[crate::outside::Planned], ws: Option<&str>) -> Option<Value> {
    let folder = a.cwd.clone().or_else(|| std::env::current_dir().ok());
    let here = folder.as_deref().unwrap_or(Path::new("."));
    let consoles: Vec<(&str, Console)> = ["r", "python"].into_iter()
        .filter(|l| plans.iter().any(|p| p.lang == *l)).map(|l| (l, console_of(l, ws))).collect();
    let console = |lang: &str| consoles.iter().find(|(l, _)| *l == lang).map(|(_, c)| c);
    let rules_of = |c: Option<&Console>| match c.and_then(|c| c.dir.as_deref().zip(c.meta.as_ref())) {
        Some((d, m)) => crate::profile::session_rules(d, m),
        None => crate::profile::script_rules(here, here),
    };
    // What asks, each with the console whose session would allow it and where it runs; what
    // grants let through.
    let mut asking: Vec<(crate::risk::Reason, Option<PathBuf>, crate::profile::Runs)> = Vec::new();
    let mut shown: Vec<(String, String)> = Vec::new();
    let mut applied: Vec<String> = Vec::new();
    let mut access = "on";
    for plan in plans {
        let c = console(plan.lang);
        let rules = rules_of(c);
        if rules.access == "on" {
            continue;
        }
        access = rules.access;
        let j = judge(plan, folder.as_deref(), c.and_then(|c| c.since));
        if j.asks.is_empty() {
            shown.extend(j.shown.filter(|s| !shown.contains(s)));
            continue;
        }
        // A script is named from where the agent is (shown_name), and reads the credentials
        // of where the command runs it.
        let runs_in = plan.dir.as_deref().unwrap_or(here);
        let runs = crate::profile::Runs::named_from(folder.as_deref().unwrap_or(runs_in), runs_in).told(plan.told);
        let allows = c.and_then(|c| c.dir.as_deref()).map(|d| crate::profile::session_allows_at(d, &runs)).unwrap_or_default();
        for r in &j.asks {
            let (left, used) = crate::risk::still_asks(r, &allows, &[]);
            if let Some(l) = left.filter(|l| !asking.iter().any(|(x, _, _)| x.text == l.text)) {
                asking.push((l, c.and_then(|c| c.dir.clone()), runs.clone()));
            }
            for u in used {
                if !applied.contains(&u) {
                    applied.push(u);
                }
            }
        }
        shown.extend(j.shown.filter(|s| !shown.contains(s)));
    }
    let session = consoles.iter().find_map(|(_, c)| c.meta.as_ref().map(|m| m.get("id").clone()));
    let entry = |decision: &str, why: &[String]| {
        let mut e = obj(vec![
            ("decision", decision.into()),
            ("lang", "gate".into()),
            ("agent", agent.into()),
            ("agent_pane", std::env::var("HERDR_PANE_ID").ok().map(Value::from).unwrap_or(Value::Null)),
            ("workspace", ws.map(Value::from).unwrap_or(Value::Null)),
            ("access", access.into()),
            ("code", a.command.as_str().into()),
            ("runs", Value::Arr(plans.iter().map(|p| Value::from(p.program.as_str())).collect())),
        ]);
        if let Some(s) = &session {
            e.set("session", s.clone());
        }
        if let Some(f) = &folder {
            e.set("project", crate::audit::project_of(f).into());
        }
        if !why.is_empty() {
            e.set("why", Value::Arr(why.iter().map(|w| Value::from(w.as_str())).collect()));
        }
        if !applied.is_empty() {
            e.set("allowed", Value::Arr(applied.iter().map(|w| Value::from(w.as_str())).collect()));
        }
        if let Some(p) = &a.purpose {
            e.set("purpose", p.as_str().into());
        }
        if let Some(c) = &a.call {
            e.set("call", c.as_str().into());
        }
        e
    };
    if asking.is_empty() {
        // What would have asked, let through by what the user allowed: in the log.
        if !applied.is_empty() {
            crate::audit::record(entry("allowed", &[]));
        }
        return None;
    }
    let why: Vec<String> = asking.iter().map(|(r, _, _)| r.text.clone()).collect();
    // `a` only when all of it can be allowed, in one console's session.
    let keep_in = asking[0].1.clone().filter(|d| asking.iter().all(|(_, x, _)| x.as_ref() == Some(d)));
    let offer = match &keep_in {
        Some(d) => crate::profile::Offer::of(d, asking.iter().map(|(r, _, runs)| (r, runs))),
        None => crate::profile::Offer::nothing(),
    };
    let mut body = a.command.clone();
    for (file, code) in &shown {
        body += &format!("\n\n── {} ──\n{code}", shown_name(file, folder.as_deref()));
    }
    let lang_shown = if plans.iter().all(|p| p.lang == "python") { "python" } else { "r" };
    match crate::eval::approve_shell(&a.command, &body, lang_shown, &why, &offer, a.purpose.as_deref()) {
        Ok(crate::eval::Approval::Run) => {
            crate::audit::record(entry("approved", &why));
            None
        }
        Ok(crate::eval::Approval::RunForSession) => {
            let mut e = entry("approved", &why);
            let since = consoles.iter().find(|(_, c)| c.dir == keep_in).and_then(|(_, c)| c.since);
            match offer.allow(since) {
                Ok(lasts) => {
                    e.set("granted", Value::Arr(offer.named().iter().map(|w| Value::from(w.as_str())).collect()));
                    if lasts {
                        e.set("granted_for", "project".into());
                    }
                }
                Err(_) => env::notify(tr("Not allowed for the session", "No se autorizó para la sesión"),
                                 tr("This command runs, but I couldn't save the permission: the next one asks again.",
                                    "Este comando corre, pero no pude guardar la autorización: el próximo vuelve a preguntar.")),
            }
            crate::audit::record(e);
            None
        }
        Ok(crate::eval::Approval::Refused(note)) => {
            let mut e = entry("refused", &why);
            if let Some(n) = &note {
                e.set("note", n.as_str().into());
            }
            crate::audit::record(e);
            let mut reason = trf!(
                "[corral] The user refused this command: Corral read the R or Python code it runs, which {}. Nothing ran. Don't run it again, nor the same code another way, unless they ask.",
                "[corral] El usuario rechazó este comando: Corral leyó el código de R o Python que ejecuta, que {}. No se ejecutó nada. No lo vuelvas a correr, ni el mismo código de otra forma, salvo que te lo pida.",
                why.join("; "));
            if let Some(n) = note {
                reason += &trf!(" They said why: \"{n}\"", " Dijo por qué: \"{n}\"");
            }
            Some(denied(agent, &reason))
        }
        Err(e) => {
            crate::audit::record(entry("not approved", &why));
            Some(denied(agent, &format!("[corral] {e}")))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each agent's hook input gives the command, the folder and its words about it.
    #[test]
    fn each_agents_shell_command_is_read_from_its_hook() {
        let claude = crate::json::parse(r#"{"session_id":"s","cwd":"/p","hook_event_name":"PreToolUse","tool_name":"Bash",
            "tool_input":{"command":"Rscript a.R","description":"Runs the cohort script"}}"#).unwrap();
        assert_eq!(asked(&claude), Some(Asked { command: "Rscript a.R".into(), cwd: Some("/p".into()), purpose: Some("Runs the cohort script".into()), call: None }));
        let gemini = crate::json::parse(r#"{"cwd":"/p","tool_name":"run_shell_command","tool_input":{"command":"python3 a.py","dir_path":"/p/sub"}}"#).unwrap();
        assert_eq!(asked(&gemini).unwrap().cwd, Some("/p/sub".into()));
        let relative = crate::json::parse(r#"{"cwd":"/p","tool_name":"run_shell_command","tool_input":{"command":"python3 a.py","dir_path":"analysis"}}"#).unwrap();
        assert_eq!(asked(&relative).unwrap().cwd, Some("/p/analysis".into()));
        let opencode = crate::json::parse(r#"{"tool_name":"bash","tool_input":{"command":"ls","workdir":"/w"}}"#).unwrap();
        assert_eq!(asked(&opencode).unwrap().cwd, Some("/w".into()));
        let codex_words = crate::json::parse(r#"{"cwd":"/p","tool_name":"Bash","tool_input":{"command":["python3","-c","print(1)"]}}"#).unwrap();
        assert_eq!(asked(&codex_words).unwrap().command, "python3 -c 'print(1)'");
        // Not a shell command: nothing to read.
        assert_eq!(asked(&crate::json::parse(r#"{"tool_name":"Read","tool_input":{"file_path":"/p/a.R"}}"#).unwrap()), None);
    }

    /// The reply that stops it, as each hook takes it.
    #[test]
    fn a_refusal_is_said_as_each_agent_reads_it() {
        let c = denied("claude", "no").to_json();
        assert!(c.contains(r#""permissionDecision":"deny""#) && c.contains(r#""hookEventName":"PreToolUse""#), "{c}");
        assert_eq!(denied("gemini", "no").to_json(), r#"{"decision":"deny","reason":"no"}"#);
        assert_eq!(denied("opencode", "no").to_json(), r#"{"decision":"deny","reason":"no"}"#);
    }

    /// What asks in a command's code: a script read from disk and named in the reason,
    /// code given inline, and what a fresh process does to itself, which doesn't ask.
    #[test]
    fn what_a_commands_code_does_is_judged_like_a_request() {
        let dir = std::env::temp_dir().join(format!("corral-gate-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("scripts")).unwrap();
        std::fs::write(dir.join("scripts/load.R"), "con <- DBI::dbConnect(RPostgres::Postgres(), password = Sys.getenv(\"DB_PASSWORD\"))\nq()\n").unwrap();
        std::fs::write(dir.join("scripts/plot.R"), "d <- read.csv('a.csv')\nwrite.csv(d, 'b.csv')\n").unwrap();
        let plans = crate::outside::planned("Rscript scripts/load.R; Rscript scripts/plot.R", Some(&dir));
        let load = judge(&plans[0], Some(&dir), None);
        assert_eq!(load.asks.len(), 1, "q() in its own R doesn't ask: {:?}", load.asks.iter().map(|r| &r.text).collect::<Vec<_>>());
        assert!(load.asks[0].text.contains("$DB_PASSWORD (scripts/load.R)"), "{}", load.asks[0].text);
        assert!(load.shown.is_some_and(|(f, c)| f.ends_with("scripts/load.R") && c.contains("dbConnect")));
        assert!(judge(&plans[1], Some(&dir), None).asks.is_empty(), "an everyday script runs");
        let inline = crate::outside::planned("python3 -c 'import shutil; shutil.rmtree(\"out\")'", Some(&dir));
        assert!(judge(&inline[0], Some(&dir), None).asks.iter().any(|r| r.kind == "deletes"));
        // Overwriting a file asks only with a session to tell it was there before.
        std::fs::write(dir.join("b.csv"), "x\n").unwrap();
        let later = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs_f64() + 60.0;
        assert!(judge(&plans[1], Some(&dir), Some(later)).asks.iter().any(|r| r.kind == "files"));
        // Two load.R in two folders are told apart, named from where the agent works.
        std::fs::create_dir_all(dir.join("a")).unwrap();
        std::fs::write(dir.join("a/load.R"), "Sys.getenv('DB_PASSWORD')\n").unwrap();
        let in_a = crate::outside::planned("cd a && Rscript load.R", Some(&dir));
        assert!(judge(&in_a[0], Some(&dir), None).asks[0].text.contains("$DB_PASSWORD (a/load.R)"));
        // Stopping another process asks; ending its own doesn't.
        let kill = crate::outside::planned("python3 -c 'import os, sys; os.kill(123, 9); sys.exit(0)'", Some(&dir));
        let asks = judge(&kill[0], Some(&dir), None).asks;
        assert!(asks.len() == 1 && asks[0].text.contains("os.kill") && !asks[0].text.contains("sys.exit"), "{:?}", asks.iter().map(|r| &r.text).collect::<Vec<_>>());
        // A script of helpers asks for what it runs, not for what a function it only
        // defines would do: the backup function's unlink() counts when the script calls it.
        std::fs::write(dir.join("scripts/helpers.R"), "respaldar <- function(f) {\n  unlink(f)\n}\nleer <- function() readRDS('r.rds')\nr <- leer()\n").unwrap();
        std::fs::write(dir.join("scripts/backup.R"), "respaldar <- function(f) {\n  unlink(f)\n}\nrespaldar('old.rds')\n").unwrap();
        let helpers = crate::outside::planned("Rscript scripts/helpers.R; Rscript scripts/backup.R", Some(&dir));
        assert!(judge(&helpers[0], Some(&dir), None).asks.is_empty());
        let backup = judge(&helpers[1], Some(&dir), None).asks;
        assert!(backup.len() == 1 && backup[0].text.contains("unlink (scripts/backup.R)"), "{:?}", backup.iter().map(|r| &r.text).collect::<Vec<_>>());
        // An R script given to Python's code as an argument isn't Python: `!is.na(x)` on a line
        // of its own asked as a shell command, and the code that ran wasn't read.
        std::fs::write(dir.join("scripts/state.R"), "d <- subset(d,\n  !is.na(x))\n").unwrap();
        let edits = |code: &str| crate::outside::planned(&format!("python3 -I - scripts/state.R <<'EOF'\n{code}\nEOF"), Some(&dir));
        assert!(judge(&edits("import sys\ns = open(sys.argv[1]).read()")[0], Some(&dir), None).asks.is_empty());
        let removes = judge(&edits("import os, sys\nos.remove(sys.argv[1])")[0], Some(&dir), None).asks;
        assert!(removes.len() == 1 && removes[0].kind == "deletes", "{:?}", removes.iter().map(|r| &r.text).collect::<Vec<_>>());
        // A script that isn't there: nothing to read, left to the agent's rules.
        let gone = crate::outside::planned("Rscript scripts/none.R", Some(&dir));
        assert!(judge(&gone[0], Some(&dir), None).asks.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
