//! The review of an agent's turn: what an agent did in the user's session to answer a
//! chat request, reviewed before it answers, when it made a decision the results rest on.
//!
//! `corral review` covers scripts; most of the work an agent does for a request goes
//! through `corral eval` in the shared session and never becomes one. At the end of each
//! turn the agent's own hook runs `corral _turn-review AGENT` (Claude Code's, Codex's and
//! Antigravity's Stop, Gemini CLI's AfterAgent, Corral's opencode plugin on session.idle). It reads,
//! from the audit log, the blocks that agent's pane ran since its last turn ended, and
//! decides by Corral's own record, not by the agent, whether they need a review: any block
//! that does more than look at the data, load a package or read a file into a name
//! (crate::risk::only_looks), or that the record shows changing the rows of a table that
//! was there or writing the project's files. A turn that only explored isn't reviewed, and
//! costs nothing: the hook ends in milliseconds.
//!
//! The reviewer is the one `review_agent` names, with the isolation `corral review` gives
//! it (crate::review::ask). Its brief is the user's request, as the agent's transcript
//! keeps it, and the blocks with what Corral recorded of each (data shapes, files, checks,
//! warnings as the user's agent_output allows) and the code of the project's files they load,
//! never the agent's conversation or summary.
//! It can't run checks here: the blocks ran in a live session, not from scratch.
//!
//! A problem or a doubt goes back to the agent before it answers (the hook's block
//! decision, which every one of these agents reads as a new message): it fixes what the
//! record shows wrong, or says why it holds, and tells the user what the review found. A
//! review with no concerns, or one that couldn't run, is a line the agent's window shows
//! the user (with Antigravity, whose hook has no such line, the agent says the latter). The turn the agent then continues isn't reviewed again. Each review is kept
//! in state_dir/verify/turn-<id>.json and goes in the audit log.
//!
//! Off with `corral config turn_review off` (on by default), and never in a sensitive
//! project, nor for code that ran in a sensitive session: neither makes connections. It
//! reviews honest work: an agent that runs this command itself, or works outside `corral
//! eval`, isn't held by it.

use crate::env;
use crate::i18n::tr;
use crate::json::{obj, Value};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Instant, UNIX_EPOCH};

/// How far back a turn reaches when Corral has no mark of when the one before it ended.
const FIRST_TURN_MINUTES: i64 = 30;
/// What of a turn goes in the brief: blocks, and bytes of code.
const MAX_BLOCKS: usize = 60;
const MAX_CODE_BYTES: usize = 150_000;
/// How much of the user's request, and how much of the audit log Corral reads from its end.
const REQUEST_CHARS: usize = 4000;
const LOG_TAIL: u64 = 8 << 20;
/// How much of a transcript Corral reads from its end, one step after another until it
/// holds the user's last message: a turn whose tool results carry plots can write more
/// than 4 MB after it.
pub(crate) const TRANSCRIPT_STEPS: [u64; 3] = [4 << 20, 16 << 20, 64 << 20];
/// What a brief holds from before its turn: how far back, and how much. The user's earlier
/// messages come from the agent's transcript, the concerns from the project's earlier
/// reviews (the latest EARLIER_REVIEWS_READ of them), the checks from the audit log.
const EARLIER_MINUTES: i64 = 24 * 60;
const MAX_EARLIER_WORDS: usize = 10;
const EARLIER_WORDS_CHARS: usize = 600;
const MAX_EARLIER_CONCERNS: usize = 15;
const EARLIER_WHY_CHARS: usize = 400;
const MAX_EARLIER_CHECKS: usize = 30;
const EARLIER_REVIEWS_READ: usize = 200;
/// What a brief holds of the project's code files the blocks load: as many as fit in
/// MAX_LOADED_BYTES, at most MAX_LOADED_FILES, without the functions the blocks don't use
/// (crate::risk::unused_functions); the names of MAX_LOADED_LISTED in all. A file past
/// MAX_LOADED_READ isn't read.
const MAX_LOADED_FILES: usize = 12;
const MAX_LOADED_BYTES: usize = 60_000;
const MAX_LOADED_LISTED: usize = 30;
const MAX_LOADED_READ: u64 = 1 << 20;
/// What a brief holds of the R and Python the agent ran in its own shell this turn: its
/// latest MAX_SHELL_COMMANDS commands, each cut to MAX_COMMAND_CHARS, and the code they ran
/// (scripts and code given to the command) up to MAX_SHELL_BYTES.
const MAX_SHELL_COMMANDS: usize = 20;
const MAX_COMMAND_CHARS: usize = 2_000;
const MAX_SHELL_BYTES: usize = 60_000;
/// How many blocks still running a pane's mark keeps for a later turn, and for how long.
const MAX_WAITING: usize = 20;
const WAITING_MINUTES: i64 = 24 * 60;

/// Whether an agent's turn is reviewed at its end (`corral config turn_review`, on by default).
pub(crate) fn on() -> bool {
    env::config().get("turn_review").str() != Some("off")
}

fn usage() -> &'static str {
    tr("usage: corral _turn-review AGENT   (an agent's end-of-turn hook runs it; the hook's input on stdin)\n\
        \x20      corral _turn-review --entries FILE [--request TEXT] [--root FOLDER] [--transcript FILE]   (blocks as the audit log keeps them; prints the review)",
       "uso: corral _turn-review AGENTE   (lo corre el hook de fin de turno de un agente; la entrada del hook por stdin)\n\
        \x20     corral _turn-review --entries ARCHIVO [--request TEXTO] [--root CARPETA] [--transcript ARCHIVO]   (bloques como los guarda el registro; imprime la revisión)")
}

/// `corral _turn-review AGENT`, an agent's end-of-turn hook; or, with --entries, the review
/// of blocks given as audit log lines (the benchmark's, as you).
pub fn run(args: &[String]) -> Result<(), String> {
    if env::wants_help(args) {
        println!("{}", usage());
        return Ok(());
    }
    if let Some(i) = args.iter().position(|a| a == "--entries") {
        return from_entries(args, i);
    }
    let agent = args.first().map(String::as_str).unwrap_or("claude");
    let mut input = String::new();
    let _ = std::io::stdin().take(1 << 20).read_to_string(&mut input);
    let input = crate::json::parse(&input).unwrap_or_else(|_| Value::obj());
    // Antigravity's hooks speak JSON of their own.
    let agy = agent == "agy";
    let input = if agy { from_agy(&input) } else { Some(input) };
    // Never in the agent's way: whatever happens, the hook ends well, saying at most a line.
    if let Some(out) = input.and_then(|input| hook(agent, &input)).and_then(|out| if agy { to_agy(&out) } else { Some(out) }) {
        println!("{}", out.to_json());
    }
    Ok(())
}

/// What Antigravity's Stop hook is given, as Claude Code's says it. None when no turn of
/// the user's ended by itself: a subagent's end, whose blocks are part of the turn that
/// sent it, or one an error, a limit or the user cut, whose blocks go with the next.
fn from_agy(input: &Value) -> Option<Value> {
    let said = |k: &str| input.get(k).str().filter(|s| !s.is_empty());
    if said("terminationReason").is_some_and(|r| r != "NO_TOOL_CALL") || said("rootConversationId").is_some_and(|root| said("conversationId") != Some(root)) {
        return None;
    }
    let mut out = obj(vec![("stop_hook_active", input.get("continuationActive").clone())]);
    for (theirs, ours) in [("cwd", "cwd"), ("lastUserInput", "prompt"), ("transcriptPath", "transcript_path")] {
        if let Some(v) = said(theirs) {
            out.set(ours, v.into());
        }
    }
    // It says whether something still runs, and its transcript what.
    if input.get("fullyIdle") == &Value::Bool(false) {
        let text = said("transcriptPath").map(|p| tail(Path::new(p), TRANSCRIPT_STEPS[0])).unwrap_or_default();
        out.set("background_tasks", Value::Arr(agy_background(&text)));
    }
    Some(out)
}

/// What still runs in the background by Antigravity's transcript: the commands and the
/// subagents it started that haven't sent their message yet, which is what wakes the agent.
/// When none shows (started before what Corral reads of it), one with no name: the turn
/// waits for it once, as for any other.
fn agy_background(text: &str) -> Vec<Value> {
    let mut running: Vec<(String, Value)> = Vec::new();
    for e in text.lines().filter_map(|l| crate::json::parse(l).ok()) {
        let content = e.get("content").str().unwrap_or("");
        let after = |mark: &str| content.split_once(mark).map(|(_, rest)| rest);
        match e.get("type").str() {
            Some("GENERIC") => {
                if let Some(rest) = after("Tool is running as a background task with task id: ") {
                    let id = rest.lines().next().unwrap_or("").trim().to_string();
                    let command = after("\nTask Description: ").map(|c| c.split("\nTask logs are available at: ").next().unwrap_or(c)).unwrap_or("");
                    running.push((id.clone(), obj(vec![("type", "shell".into()), ("id", id.into()), ("command", command.into())])));
                } else if let Some(made) = after("Created the following subagent:").and_then(|rest| crate::json::parse(rest).ok()) {
                    let id = made.get("conversationId").str().unwrap_or("").to_string();
                    running.push((id.clone(), obj(vec![("type", "subagent".into()), ("id", id.into())])));
                }
            }
            Some("SYSTEM_MESSAGE") => running.retain(|(id, _)| after(" sender=").and_then(|s| s.split_whitespace().next()) != Some(id)),
            _ => {}
        }
    }
    if running.is_empty() {
        return vec![obj(vec![("type", "subagent".into()), ("id", "unnamed".into())])];
    }
    running.into_iter().map(|(_, task)| task).collect()
}

/// The answer for an agent whose window has no line for the user: what they should know, a
/// review that couldn't run or that missed part of the code, the agent tells them. One with
/// no concerns goes in herdr's notification, which is off unless they turned it on: what
/// they aren't told is that all is well.
fn told_by_agent(mut answer: Value, r: &Value) -> Value {
    let shown = answer.get("systemMessage").str().unwrap_or("").to_string();
    let whole = r.get("unseen").num().unwrap_or(0.0) == 0.0;
    match r.get("outcome").str() {
        Some("concerns") => {}
        Some("no concerns") if whole => env::toast(tr("Turn reviewed", "Turno revisado"), &shown),
        _ => {
            answer.set("decision", "block".into());
            answer.set("reason", trf!("[corral] {shown} There is nothing for you to fix: your answer stands as it is. Don't repeat it or run anything; tell the user this in one line, in their language, and end your turn.",
                                      "[corral] {shown} No tienes nada que corregir: tu respuesta queda como está. No la repitas ni ejecutes nada; cuéntale esto al usuario en una línea, en su idioma, y termina tu turno.").into());
        }
    }
    answer
}

/// The hook's answer as Antigravity takes it: the review keeps the agent going. It has no
/// line for the user, and an answer with a key it doesn't know is dropped whole.
fn to_agy(out: &Value) -> Option<Value> {
    (out.get("decision").str() == Some("block")).then(|| obj(vec![("decision", "continue".into()), ("reason", out.get("reason").clone())]))
}

/// What the hook answers the agent, if anything: a block with the review for it, or a line
/// for the user.
fn hook(agent: &str, input: &Value) -> Option<Value> {
    // Corral's consoles are herdr panes, and the audit log names the agent's pane.
    let pane = std::env::var("HERDR_PANE_ID").ok().filter(|p| !p.is_empty())?;
    // Where the agent is now, which its shell commands ran from, and the project the turn
    // belongs to, which is the console's.
    let cwd = input.get("cwd").str().map(PathBuf::from).or_else(|| std::env::current_dir().ok());
    let console = crate::profile::console_here();
    let root = turn_root(console.as_ref(), cwd.as_deref());
    let now = now_text();
    let mark = mark_file(&pane);
    let (since, last, mut waiting) = read_mark(&mark, &now);
    // What the agent still has running in the background, and the turn held for it, if one is.
    let running = in_background(input, cwd.as_deref());
    let mut held = Held::take(&mut waiting, &now);
    held.let_go.retain(|t| running.contains(t));
    let log = log_tail();
    // A block still running isn't reviewed yet: where its code takes the session isn't
    // known. It waits in the mark, and the first turn to end after it did reviews it.
    let (blocks, still) = sort_out(waiting, turn_blocks(&log, &pane, &since, last.as_deref()), &now, |e| run_ended(e, &log), session_alive);
    let blocks: Vec<Value> = blocks.into_iter().map(|e| with_end(e, &log)).map(|e| match crate::audit::is_job(&e) && crate::audit::open(&e) {
        // It ended after the log was read.
        true => with_end(e, &log_tail()),
        false => e,
    }).collect();
    // This turn ends now, reviewed or not: the next one starts after the log's last line.
    if let Some(dir) = mark.parent() {
        let _ = std::fs::create_dir_all(dir);
        env::make_private(dir);
    }
    let still: String = still.iter().map(|e| e.to_json() + "\n").collect();
    let write_mark = |held: &Held| {
        let _ = env::write_private(&mark, format!("{now}\n{}\n{still}{}", log.lines().last().unwrap_or(""), held.line()).as_bytes());
    };
    write_mark(&held);
    // What the agent did outside Corral this turn goes in the audit log, reviewed or not;
    // in a sensitive project the user hears it now.
    let outside = crate::outside::record_turn(agent, input, &pane, &log, cwd.as_deref());
    // Sensitive when the project is, or the folder the agent moved to.
    let local_only = crate::profile::local_only(root.as_deref()) || crate::profile::local_only(cwd.as_deref());
    let said = if local_only { crate::outside::line_for_user(&outside) } else { None };
    // The turn the agent continued after a review isn't reviewed again.
    if !on() || input.get("stop_hook_active") == &Value::Bool(true) {
        return said;
    }
    let Some(root) = root else { return said };
    // What the agent ran in its own shell is part of the turn: what it found may come from it.
    let shell: Vec<Value> = outside.into_iter().filter(ran_code).collect();
    let request = request_of(input);
    let (blocks, shell) = held.with(blocks, shell, request.as_deref());
    // It leaves the mark before anything else can stop the hook: a turn is reviewed once.
    write_mark(&held);
    if local_only || in_sensitive_session(&blocks) || in_sensitive_session(&shell) {
        return said;
    }
    // Where the console's code runs, which the files its blocks load are found from, as
    // `corral eval` judges them: the console's working folder now. None when the console
    // ended before the turn did: then no file is read for its blocks, since where their
    // paths point isn't known. The agent's shell commands ran from the agent's folder.
    let here = console_folder(console.as_ref(), crate::profile::live_cwd);
    let shells = shell_runs(&shell, cwd.as_deref().unwrap_or(&root), read_kept);
    let read: Vec<Value> = blocks.iter().map(|e| with_script(e, read_kept)).collect();
    if !needs_review(&read, here.as_deref()) && shell_reasons(&shells).is_empty() {
        return said;
    }
    // The agent only stopped to wait for work of its own in the background, which wakes it:
    // what it tells the user comes then, and the turn is reviewed with it.
    if held.waits(&running) {
        write_mark(&Held { request, blocks, shell, ..held });
        return said;
    }
    write_mark(&held);
    let transcript = input.get("transcript_path").str().map(Path::new);
    let mut r = review_turn(&read, &shells, Folders { project: &root, here: here.as_deref() }, request.as_deref(), agent, transcript, &log);
    // What you approved of this turn while it ran, before this review.
    let approved = crate::approved_job::reviewed(&r);
    if !approved.is_empty() {
        if r.get("outcome").str() == Some("concerns") {
            let n = |k: &str| r.get(k).num().unwrap_or(0.0) as usize;
            crate::plots::desktop_notice(tr("What you approved was reviewed", "Se revisó lo que aprobaste"),
                &format!("{}: {}", approved.join(", "), crate::review::found(n("problems"), n("doubts"))));
        }
        r.set("approved_before", Value::Arr(approved.into_iter().map(Value::from).collect()));
    }
    let answer = answer_for_agent(&r);
    Some(if agent == "agy" { told_by_agent(answer, &r) } else { answer })
}

/// The work of the agent's own still running in the background as its turn ends, by its
/// ids: a command that runs R, Python, DuckDB or a SQL client (or corral eval or run), or a
/// subagent. Claude Code says it (`background_tasks`), Antigravity's transcript too
/// (from_agy), and both wake the agent when one ends; other agents don't have it.
fn in_background(input: &Value, cwd: Option<&Path>) -> Vec<String> {
    input.get("background_tasks").arr().iter()
        .filter(|t| match t.get("type").str() {
            Some("shell") => t.get("command").str().is_some_and(|c| c.contains("corral eval") || c.contains("corral run") || crate::outside::runs_code(c, cwd)),
            Some("subagent" | "workflow") => true,
            _ => false,
        })
        .filter_map(|t| t.get("id").str().map(String::from)).collect()
}

/// A turn that ended only to wait for work in the background, kept in the pane's mark until
/// the agent goes on: on a real project, a turn was reviewed as its scripts ran, the agent
/// read their results in the turn it continued, which isn't reviewed again, and the blocks
/// that made the answer's figures were never reviewed.
#[derive(Default)]
struct Held {
    /// What the user asked, to tell whether the turn that goes on is still about it.
    request: Option<String>,
    /// What ran in the background when it was held.
    tasks: Vec<String>,
    /// What isn't waited for any more: a review went ahead while it ran.
    let_go: Vec<String>,
    /// The turn's blocks and the agent's own commands, as the audit log has them.
    blocks: Vec<Value>,
    shell: Vec<Value>,
}

impl Held {
    /// The held turn among what a mark keeps waiting, taken out of it, without what is a
    /// day old.
    fn take(waiting: &mut Vec<Value>, now: &str) -> Held {
        let Some(at) = waiting.iter().position(|e| !e.get("held").is_null()) else { return Held::default() };
        let line = waiting.remove(at);
        let h = line.get("held");
        let ids = |k: &str| h.get(k).arr().iter().filter_map(|t| t.str().map(String::from)).collect();
        let day_ago = minutes_before(now, WAITING_MINUTES);
        let recent = |k: &str| h.get(k).arr().iter().filter(|e| e.get("time").str().is_some_and(|t| t > day_ago.as_str())).cloned().collect();
        Held {
            request: h.get("request").str().map(String::from),
            tasks: ids("tasks"),
            let_go: ids("let_go"),
            blocks: recent("blocks"),
            shell: recent("shell"),
        }
    }

    /// Its line in the mark; nothing when there is nothing to keep.
    fn line(&self) -> String {
        if self.let_go.is_empty() && self.blocks.is_empty() && self.shell.is_empty() {
            return String::new();
        }
        let ids = |v: &[String]| Value::Arr(v.iter().map(|t| t.as_str().into()).collect());
        let held = obj(vec![
            ("request", self.request.as_deref().map(Value::from).unwrap_or(Value::Null)),
            ("tasks", ids(&self.tasks)),
            ("let_go", ids(&self.let_go)),
            ("blocks", Value::Arr(self.blocks.clone())),
            ("shell", Value::Arr(self.shell.clone())),
        ]);
        obj(vec![("held", held)]).to_json() + "\n"
    }

    /// Whether the turn waits for what runs now: for as long as something in it changes, one
    /// script after another. When a turn ends with the same still running, it is let go and
    /// the review goes ahead, so a server that never ends delays one by a turn at most.
    fn waits(&mut self, running: &[String]) -> bool {
        let awaited: Vec<String> = running.iter().filter(|t| !self.let_go.contains(t)).cloned().collect();
        let changed = awaited.iter().any(|t| !self.tasks.contains(t)) || self.tasks.iter().any(|t| !awaited.contains(t));
        if !awaited.is_empty() && changed {
            self.tasks = awaited;
            return true;
        }
        self.let_go.extend(awaited);
        self.tasks.clear();
        false
    }

    /// The turn that ends now with the held one before it, which leaves the mark; marked as
    /// an earlier turn's when the user has asked something else since.
    fn with(&mut self, blocks: Vec<Value>, shell: Vec<Value>, request: Option<&str>) -> (Vec<Value>, Vec<Value>) {
        let same = self.request.as_deref() == request;
        let join = |held: &mut Vec<Value>, now: Vec<Value>| {
            let mut all = std::mem::take(held);
            if !same {
                all.iter_mut().for_each(|e| e.set("earlier_turn", true.into()));
            }
            all.extend(now);
            all
        };
        (join(&mut self.blocks, blocks), join(&mut self.shell, shell))
    }
}

/// The project a turn belongs to: the folder this workspace's console started in, as
/// `corral eval` and the record of what the agent did outside Corral name it, else where
/// the agent is. An agent moves in its own shell (`cd` into its scratch folder) and its
/// turn is still the project's: on a real project, a turn whose last command ran from the
/// scratch folder was reviewed as that folder's, without the concerns raised before in
/// the project, and the reviewer raised one of them again.
/// Where a console's code runs: its working folder now (`live`, from its process), else the
/// one its meta.json names. None without a console.
fn console_folder(console: Option<&Value>, live: impl Fn(&Value) -> Option<PathBuf>) -> Option<PathBuf> {
    let s = console?;
    live(s).or_else(|| s.get("cwd").str().filter(|d| !d.is_empty()).map(PathBuf::from))
}

fn turn_root(console: Option<&Value>, cwd: Option<&Path>) -> Option<PathBuf> {
    console.and_then(|s| [s.get("started_in").str(), s.get("cwd").str()].into_iter().flatten().find(|d| !d.is_empty()).map(PathBuf::from))
        .or_else(|| cwd.map(Path::to_path_buf))
}

/// The time as the audit log writes it.
fn now_text() -> String {
    let (y, mo, d, h, mi, s) = env::local_now();
    format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02}")
}

/// `t` (as the audit log writes times) `minutes` earlier.
fn minutes_before(t: &str, minutes: i64) -> String {
    let n = |a: usize, b: usize| t.get(a..b).and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
    let (y, mo, d, h, mi, s) = (n(0, 4), n(5, 7), n(8, 10), n(11, 13), n(14, 16), n(17, 19));
    let total = crate::audit::days_from_civil(y, mo, d) * 1440 + h * 60 + mi - minutes;
    let (days, rest) = (total.div_euclid(1440), total.rem_euclid(1440));
    let (y, mo, d) = civil_from_days(days);
    format!("{y:04}-{mo:02}-{d:02} {:02}:{:02}:{s:02}", rest / 60, rest % 60)
}

/// The date of a count of days since 1970-01-01 (Howard Hinnant's civil_from_days).
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// Where the end of a pane's last turn is kept.
fn mark_file(pane: &str) -> PathBuf {
    let name: String = pane.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    env::state_dir().join("turns").join(name)
}

/// When the pane's last turn ended, the audit log's last line then, and the blocks still
/// running that wait for a later turn; with no mark, a while before `now`. The mark's
/// first line is its time, the second that line, and each one after a block waiting.
fn read_mark(mark: &Path, now: &str) -> (String, Option<String>, Vec<Value>) {
    let text = std::fs::read_to_string(mark).unwrap_or_default();
    let mut lines = text.lines();
    let time = lines.next().unwrap_or("").trim();
    let since = if time.len() == 19 { time.to_string() } else { minutes_before(now, FIRST_TURN_MINUTES) };
    let last = lines.next().filter(|l| !l.is_empty()).map(String::from);
    (since, last, lines.filter_map(|l| crate::json::parse(l).ok()).collect())
}

/// The blocks to review now, and those still running to wait for. Earlier turns' blocks
/// that have ended come first, marked so; one whose session is gone, or that waited a day,
/// is let go.
fn sort_out(waiting: Vec<Value>, blocks: Vec<Value>, now: &str, ended: impl Fn(&Value) -> bool, alive: impl Fn(&Value) -> bool) -> (Vec<Value>, Vec<Value>) {
    let day_ago = minutes_before(now, WAITING_MINUTES);
    let (mut ready, mut still) = (Vec::new(), Vec::new());
    for mut e in waiting {
        // Asked first: one that ends between the two questions has ended, and isn't gone.
        let there = alive(&e);
        if ended(&e) {
            e.set("earlier_turn", true.into());
            ready.push(e);
        } else if there && e.get("time").str().is_some_and(|t| t > day_ago.as_str()) {
            still.push(e);
        }
    }
    for e in blocks {
        if ended(&e) {
            ready.push(e);
        } else {
            still.push(e);
        }
    }
    let over = still.len().saturating_sub(MAX_WAITING);
    (ready, still.split_off(over))
}

/// Whether a block's console session is still there; for a job, whether it still runs.
fn session_alive(e: &Value) -> bool {
    if crate::audit::is_job(e) {
        return crate::jobs::going(e);
    }
    safe_name(e.get("session")).is_some_and(|id| env::sessions().iter().any(|s| s.get("id").str() == Some(id)))
}

/// The end of the audit log, where a turn's lines are.
fn log_tail() -> String {
    tail(&crate::audit::file(), LOG_TAIL)
}

/// The last `max` bytes of a file, from its first whole line.
pub(crate) fn tail(path: &Path, max: u64) -> String {
    let Ok(mut f) = std::fs::File::open(path) else { return String::new() };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let from = len.saturating_sub(max);
    let _ = f.seek(SeekFrom::Start(from));
    let mut bytes = Vec::new();
    let _ = f.read_to_end(&mut bytes);
    let text = String::from_utf8_lossy(&bytes).into_owned();
    if from > 0 {
        text.split_once('\n').map(|(_, rest)| rest.to_string()).unwrap_or_default()
    } else {
        text
    }
}

/// The end of an agent's transcript that holds the last message the user typed, and with
/// it the whole turn since: read in growing steps, up to the last one.
fn transcript_turn(path: &Path) -> String {
    transcript_turn_in(path, &TRANSCRIPT_STEPS)
}

fn transcript_turn_in(path: &Path, steps: &[u64]) -> String {
    transcript_back(path, steps, 1)
}

/// The end of a transcript that holds the last `want` messages the user typed, read in
/// growing steps, up to the last one.
fn transcript_back(path: &Path, steps: &[u64], want: usize) -> String {
    let len = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let mut text = String::new();
    for &max in steps {
        text = tail(path, max);
        let enough = if want <= 1 { last_user_message(&text).is_some() } else { user_messages(&text).len() >= want };
        if max >= len || enough {
            break;
        }
    }
    text
}

/// The blocks `pane`'s agent ran in a console since its last turn ended: requests in R,
/// Python or SQL that ran (to their end, to an error, or still running when corral eval
/// stopped waiting: run_ended says whether they have since). The turn starts after `last`, the log's last line when the one before
/// it ended, by the log's own order: a time can go back (an hour when the clocks change).
/// When the log no longer has that line, after `since` by time.
fn turn_blocks(log: &str, pane: &str, since: &str, last: Option<&str>) -> Vec<Value> {
    let lines: Vec<&str> = log.lines().collect();
    let entries: Vec<Value> = match last.and_then(|l| lines.iter().rposition(|x| *x == l)) {
        Some(i) => lines[i + 1..].iter().filter_map(|l| crate::json::parse(l).ok()).collect(),
        None => {
            let mut after: Vec<Value> = lines.iter().rev().filter_map(|l| crate::json::parse(l).ok())
                .take_while(|e| e.get("time").str().is_some_and(|t| t > since)).collect();
            after.reverse();
            after
        }
    };
    entries.into_iter()
        .filter(|e| e.get("agent_pane").str() == Some(pane)
            && matches!(e.get("lang").str(), Some("r" | "python" | "sql"))
            && e.get("decision").str() == Some("ran")
            && e.get("status").str() != Some("expired"))
        .collect()
}

/// Whether a block ran in a sensitive session: its record says so (crate::eval), the
/// session carries the mark, or its rules say so now, where it is or where it last was
/// when its console has ended (code that kept running after corral eval stopped waiting
/// may have taken it into a sensitive project). A block that kept running, in a session
/// Corral can no longer read, counts as sensitive: where it went isn't known.
fn in_sensitive_session(blocks: &[Value]) -> bool {
    blocks.iter().any(|e| {
        if e.get("sensitive") == &Value::Bool(true) {
            return true;
        }
        let Some(id) = safe_name(e.get("session")) else { return false };
        let dir = env::state_dir().join("sessions").join(id);
        if dir.join("sensitive").exists() {
            return true;
        }
        match std::fs::read_to_string(dir.join("meta.json")).ok().and_then(|t| crate::json::parse(&t).ok()) {
            Some(meta) => crate::profile::session_rules(&dir, &meta).sensitive,
            None => e.get("status").str() == Some("timeout"),
        }
    })
}

/// Whether a block's run has ended: one still running when corral eval stopped waiting gets
/// a line in the log with its end (crate::witness). Without one (its witness was stopped
/// too), its result in its session's eval folder says so, once it has been there longer
/// than that line takes.
fn run_ended(e: &Value, log: &str) -> bool {
    if !crate::audit::open(e) || end_in(e, log).is_some() {
        return true;
    }
    if crate::audit::is_job(e) {
        return !crate::jobs::going(e);
    }
    match (safe_name(e.get("session")), safe_name(e.get("request"))) {
        (Some(sid), Some(rid)) => env::state_dir().join("sessions").join(sid).join("eval").join(format!("{rid}.json"))
            .metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|t| t > std::time::Duration::from_secs(3)),
        _ => false,
    }
}

/// The line of the log with a block's end, for a job or one that outlived its corral eval.
fn end_in(e: &Value, log: &str) -> Option<Value> {
    let rid = e.get("request").str().filter(|_| crate::audit::open(e))?;
    log.lines().rev().filter(|l| l.contains(rid)).filter_map(|l| crate::json::parse(l).ok()).find(|l| crate::audit::ends(e, l))
}

/// A block with its end, when the log has it in a line of its own.
fn with_end(mut e: Value, log: &str) -> Value {
    if let Some(end) = end_in(&e, log) {
        crate::audit::add_end(&mut e, &end);
    }
    e
}

/// A block as the review reads it: one that ran a script apart from the session (corral
/// run) has the command for its code in the log, and here the script's, as `read` gives
/// the copy kept of it, its secrets hidden. `ran` keeps the command.
fn with_script(e: &Value, read: impl Fn(&Value) -> Option<Vec<u8>>) -> Value {
    let mut e = e.clone();
    let Some(script) = e.get("scripts").arr().first().filter(|_| crate::audit::is_job(&e)).cloned() else { return e };
    let name = script.get("path").str().unwrap_or("").to_string();
    let body = if crate::review::secret_file(&name) { None } else { read(&script) };
    let command = crate::review::hide_shell_secrets(e.get("code").str().unwrap_or(""));
    let code = match body {
        Some(b) => crate::review::hide_secrets(&String::from_utf8_lossy(&b), false),
        None if crate::review::secret_file(&name) => format!("# {name}: not shown, since its name says it holds credentials\n"),
        None => format!("# {name}: Corral has no copy of it\n"),
    };
    e.set("code", code.into());
    e.set("ran", command.into());
    e
}

/// A name from the audit log that can be a file's: no path in it.
fn safe_name(v: &Value) -> Option<&str> {
    v.str().filter(|n| !n.is_empty() && !n.contains('/') && !n.starts_with('.'))
}

/// What in a block makes the turn worth a review, by Corral's own record: the decisions its
/// classifier names (dropping, inventing or sampling data; a model or a test), a table that
/// was there with other rows or columns after it, or that isn't a table after it (d[, 1]
/// keeps one column as a vector), or the files it wrote, in the project or in a shared
/// folder outside it, not in one for scratch work.
fn decisions_in(e: &Value, here: Option<&Path>) -> Vec<String> {
    let mut out = named_decisions(e, here);
    let size = |c: &Value, k: &str, i: usize| c.get(k).arr().get(i).and_then(Value::num);
    let changed = |c: &Value, i: usize| matches!((size(c, "before", i), size(c, "after", i)), (Some(b), Some(a)) if a != b);
    for c in e.get("changes").arr() {
        let Some(n) = c.get("name").str() else { continue };
        if size(c, "before", 1).is_some() && size(c, "after", 1).is_none() {
            out.push(format!("{n} isn't the table it was"));
            continue;
        }
        if changed(c, 0) {
            out.push(format!("rows of {n} changed"));
        }
        if changed(c, 1) {
            out.push(format!("columns of {n} changed"));
        }
    }
    out.extend(e.get("files").arr().iter()
        .filter(|f| matches!(f.get("change").str(), Some("new" | "changed")))
        .filter_map(|f| f.get("path").str().filter(|p| !crate::elsewhere::is_scratch(p)).map(|p| format!("wrote {p}"))));
    out
}

/// The decisions Corral's classifier names in a block's code: dropping, inventing or
/// sampling data, and models and tests.
/// `here`: where the console's code runs, which the scripts the block runs are read from
/// (None: none is read).
fn named_decisions(e: &Value, here: Option<&Path>) -> Vec<String> {
    let lang = e.get("lang").str().unwrap_or("r");
    let code = e.get("code").str().unwrap_or("");
    let place = crate::risk::Place { folder: here, since: None, functions: None };
    crate::risk::with_scripts_read(|| crate::risk::chunk_reasons(lang, code, place)).0.into_iter()
        .filter(|r| matches!(r.kind, "bias" | "models"))
        .map(|r| r.text).collect()
}

/// Why a turn needs a review, block by block: one does more than look (a filter, a join, a
/// recode, a computed answer…), or its record shows a decision looking can hide (head()
/// kept in place of the table, a file written). None: it only explored.
fn review_reasons(blocks: &[Value], here: Option<&Path>) -> Vec<String> {
    blocks.iter().enumerate().flat_map(|(i, e)| {
        let mut why = decisions_in(e, here);
        if !crate::risk::only_looks(e.get("lang").str().unwrap_or("r"), e.get("code").str().unwrap_or("")) {
            why.push("more than looking".into());
        }
        why.into_iter().map(move |w| format!("block {}: {w}", i + 1))
    }).collect()
}

fn needs_review(blocks: &[Value], here: Option<&Path>) -> bool {
    !review_reasons(blocks, here).is_empty()
}

/// A command the agent ran in its own shell this turn that ran R, Python, DuckDB or a SQL
/// client, as the end of the turn recorded it (crate::outside::record_turn).
fn ran_code(e: &Value) -> bool {
    e.get("decision").str() == Some("outside") && e.get("lang").str() == Some("shell") && !e.get("runs").arr().is_empty()
}

/// A command of the agent's own shell, as the brief shows it.
pub(crate) struct Shell {
    /// The command, its secrets hidden, cut to MAX_COMMAND_CHARS.
    command: String,
    /// The R or Python code it ran: each script it ran, then code given to it with -e or
    /// -c or on its input.
    code: Vec<ShellCode>,
    earlier_turn: bool,
}

pub(crate) struct ShellCode {
    /// The script's path (from the project, or ~/…), or what the code was given to.
    name: String,
    lang: &'static str,
    /// Its lines, numbered and secrets hidden: a script as Corral kept it when the turn
    /// ended. None when there is none to show (`note` says why).
    text: Option<String>,
    note: Option<&'static str>,
    /// Whether the code only looks at data (crate::risk::only_looks); code Corral doesn't
    /// have (no copy kept, past 1 MB, or a name that says it holds credentials) counts as
    /// looking: there is nothing to review.
    looks: bool,
    /// Whether it is a script file, not code given to the command.
    script: bool,
}

/// A kept script's text, from its entry in an `outside` line.
fn read_kept(script: &Value) -> Option<Vec<u8>> {
    crate::outside::kept_copy(script).and_then(|p| std::fs::read(p).ok())
}

/// The commands of the agent's own shell `entries` record (the latest MAX_SHELL_COMMANDS),
/// with the R and Python code each ran: its scripts, as `read` gives their copies, and the
/// code given to it (crate::outside::planned), up to MAX_SHELL_BYTES in all.
fn shell_runs(entries: &[Value], root: &Path, read: impl Fn(&Value) -> Option<Vec<u8>>) -> Vec<Shell> {
    let mut left = MAX_SHELL_BYTES;
    let mut out = Vec::new();
    for e in entries.iter().skip(entries.len().saturating_sub(MAX_SHELL_COMMANDS)) {
        let command = e.get("code").str().unwrap_or("");
        // Each piece of code: its name, language, text, a note on it and whether it is a script.
        type Piece = (String, &'static str, Option<String>, Option<&'static str>, bool);
        let mut code: Vec<Piece> = Vec::new();
        for s in e.get("scripts").arr() {
            let Some(lang) = crate::outside::script_lang(s) else { continue };
            let name = s.get("path").str().unwrap_or("").to_string();
            if crate::review::secret_file(&name) {
                code.push((name, lang, None, Some("not shown, since its name says it holds credentials"), true));
                continue;
            }
            let body = (s.get("missing") != &Value::Bool(true)).then(|| read(s)).flatten();
            let note = match &body {
                None if s.get("missing") == &Value::Bool(true) => Some("not there when the turn ended"),
                None => Some("Corral has no copy of it"),
                Some(_) if s.get("edited_after") == &Value::Bool(true) => Some("the agent changed it after it ran: this may not be what ran"),
                Some(_) => None,
            };
            code.push((name, lang, body.map(|b| String::from_utf8_lossy(&b).into_owned()), note, true));
        }
        for p in crate::outside::planned(command, Some(root)) {
            // A script it names is above, as kept; this is code given to the command itself.
            if let (None, Some(c)) = (&p.file, p.code) {
                code.push((format!("code given to {}", p.program), p.lang, Some(c), None, false));
            }
        }
        let code = code.into_iter().map(|(name, lang, raw, note, script)| {
            let looks = raw.as_deref().is_none_or(|c| crate::risk::only_looks(lang, c));
            let shown = raw.map(|c| crate::review::numbered(&crate::review::hide_secrets(&c, false)));
            let (text, note) = match shown {
                Some(t) if t.len() <= left => {
                    left -= t.len();
                    (Some(t), note)
                }
                Some(_) => (None, Some("past what the brief holds")),
                None => (None, note),
            };
            ShellCode { name, lang, text, note, looks, script }
        }).collect();
        out.push(Shell { command: cut(&crate::review::hide_shell_secrets(command), MAX_COMMAND_CHARS), code,
                         earlier_turn: e.get("earlier_turn") == &Value::Bool(true) });
    }
    out
}

/// Why the turn needs a review for what the agent ran in its own shell: a script of R or
/// Python that does more than look. Code given to the command (-e, -c, a here-document) is
/// in the brief of a turn reviewed, but doesn't start a review by itself: on a real log,
/// 51 of the 54 such commands that did more than look were the agent looking at a file
/// with a loop that prints, which would have sent 22 of 30 turns to review.
fn shell_reasons(shells: &[Shell]) -> Vec<String> {
    shells.iter().enumerate().filter(|(_, s)| s.code.iter().any(|c| c.script && !c.looks))
        .map(|(i, _)| format!("shell {}: a script that does more than look", i + 1)).collect()
}

/// The user's request this turn answers, in their words: given by the hook (Gemini CLI's
/// prompt, opencode's plugin), else the last message of theirs in the agent's transcript.
fn request_of(input: &Value) -> Option<String> {
    let given = input.get("prompt").str().map(String::from)
        .or_else(|| input.get("transcript_path").str().and_then(|p| last_user_message(&transcript_turn(Path::new(p)))));
    given.map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).map(|t| {
        if t.chars().count() > REQUEST_CHARS { t.chars().take(REQUEST_CHARS).collect::<String>() + " […]" } else { t }
    })
}

/// Whether a transcript's line names a user: only one that does can be a message of theirs,
/// and the others aren't parsed.
fn names_user(line: &str) -> bool {
    line.contains("\"user\"") || line.contains("\"USER_INPUT\"")
}

/// The last message the user typed in a transcript.
fn last_user_message(text: &str) -> Option<String> {
    text.lines().rev().filter(|l| names_user(l)).filter_map(|l| crate::json::parse(l).ok()).find_map(|e| user_words(&e))
}

/// Every message the user typed in a transcript, oldest first.
fn user_messages(text: &str) -> Vec<String> {
    text.lines().filter(|l| names_user(l)).filter_map(|l| crate::json::parse(l).ok()).filter_map(|e| user_words(&e)).collect()
}

/// `text` cut to `max` characters, with " […]" when it was longer.
fn cut(text: &str, max: usize) -> String {
    if text.chars().count() > max { text.chars().take(max).collect::<String>() + " […]" } else { text.to_string() }
}

/// What a turn's reviewer is told of what came before it, from records the agent doesn't
/// write: the messages the user typed before this request in the agent's conversation, the
/// concerns earlier reviews of turns in this project raised in the last day, and the checks
/// the project's sessions recorded since the first of those. With them, a choice the user
/// made, or a concern a check settled, isn't raised again; one still open is marked as
/// raised before. What the user decided about the project (crate::decisions) comes whatever
/// its age: a day after a concern, its checks no longer do.
#[derive(Default)]
pub(crate) struct Earlier {
    pub decided: Option<String>,
    pub words: Vec<String>,
    pub concerns: Vec<String>,
    pub checks: Vec<String>,
}

impl Earlier {
    /// What came before a turn: up to its latest block, `transcript` the agent's (none for
    /// opencode's plugin, nor in the benchmark), `log` the end of the audit log, `reviews`
    /// the folder of Corral's reviews.
    fn of(blocks: &[Value], root: &Path, transcript: Option<&Path>, log: &str, reviews: &Path, restricted: bool) -> Earlier {
        let until = blocks.iter().filter_map(|e| e.get("time").str()).max().map(String::from).unwrap_or_else(now_text);
        let since = minutes_before(&until, EARLIER_MINUTES);
        let words = transcript.map(earlier_words).unwrap_or_default();
        let (concerns, first) = earlier_concerns(reviews, root, &since, &until, restricted);
        let checks = first.map(|t| checks_since(log, &crate::audit::project_of(root), &t, &until, blocks)).unwrap_or_default();
        Earlier { decided: crate::decisions::for_brief(root), words, concerns, checks }
    }
}

/// The messages the user typed before this turn's request (the transcript's last), oldest
/// first: the latest MAX_EARLIER_WORDS, each on one line and cut.
fn earlier_words(path: &Path) -> Vec<String> {
    let mut all = user_messages(&transcript_back(path, &TRANSCRIPT_STEPS, MAX_EARLIER_WORDS + 1));
    all.pop();
    let skip = all.len().saturating_sub(MAX_EARLIER_WORDS);
    all.into_iter().skip(skip).map(|w| cut(&crate::audit::one_line(&w), EARLIER_WORDS_CHARS)).collect()
}

/// The concerns (wrong, doubtful) earlier reviews of turns in `root` raised between `since`
/// and `until`, one line each, oldest first, the latest MAX_EARLIER_CONCERNS; and the time of
/// the first one's review. With the user's rules keeping values from agents, only reviews
/// made under such rules: a review with full output could quote one.
fn earlier_concerns(dir: &Path, root: &Path, since: &str, until: &str, restricted: bool) -> (Vec<String>, Option<String>) {
    let mut names: Vec<String> = std::fs::read_dir(dir).into_iter().flatten().flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| n.starts_with("turn-") && n.ends_with(".json")).collect();
    names.sort_unstable_by(|a, b| b.cmp(a));
    let here = root.display().to_string();
    let mut found: Vec<(String, String)> = Vec::new();
    for name in names.iter().take(EARLIER_REVIEWS_READ) {
        let Some(r) = std::fs::read_to_string(dir.join(name)).ok().and_then(|t| crate::json::parse(&t).ok()) else { continue };
        let time = r.get("time").str().unwrap_or("");
        if r.get("root").str() != Some(here.as_str()) || time < since || time >= until || (restricted && r.get("restricted") != &Value::Bool(true)) {
            continue;
        }
        for d in r.get("decisions").arr().iter().rev() {
            let Some(verdict) = d.get("verdict").str().filter(|v| matches!(*v, "wrong" | "doubtful")) else { continue };
            found.push((time.to_string(), format!("- {} {verdict}: {}: {}", time.get(11..16).unwrap_or(""),
                crate::audit::one_line(d.get("decision").str().unwrap_or("")), cut(&crate::audit::one_line(d.get("why").str().unwrap_or("")), EARLIER_WHY_CHARS))));
        }
        if found.len() >= MAX_EARLIER_CONCERNS {
            break;
        }
    }
    found.truncate(MAX_EARLIER_CONCERNS);
    found.reverse();
    let first = found.first().map(|(t, _)| t.clone());
    (found.into_iter().map(|(_, l)| l).collect(), first)
}

/// The checks (stopifnot, assert) the project's sessions recorded between `since` and
/// `until`, by their labels, the latest MAX_EARLIER_CHECKS, oldest first: not this turn's
/// blocks (the brief gives theirs), nor a sensitive session's.
fn checks_since(log: &str, project: &str, since: &str, until: &str, blocks: &[Value]) -> Vec<String> {
    let this_turn: Vec<(&str, &str)> = blocks.iter().map(|e| (e.get("time").str().unwrap_or(""), e.get("agent_pane").str().unwrap_or(""))).collect();
    let mut out = Vec::new();
    for l in log.lines().filter(|l| l.contains("\"checks\"")) {
        let Ok(e) = crate::json::parse(l) else { continue };
        let time = e.get("time").str().unwrap_or("");
        if e.get("decision").str() != Some("ran") || e.get("project").str() != Some(project) || time < since || time > until
            || this_turn.contains(&(time, e.get("agent_pane").str().unwrap_or(""))) || in_sensitive_session(std::slice::from_ref(&e)) {
            continue;
        }
        let at = time.get(11..16).unwrap_or("");
        out.extend(e.get("checks").arr().iter().filter_map(|c| {
            let label = crate::audit::one_line(c.get("check").str()?);
            Some(if c.get("ok") == &Value::Bool(true) { trf!("- {at} check held: {label}", "- {at} comprobación cumplida: {label}") }
                 else { trf!("- {at} check failed: {label}", "- {at} comprobación fallida: {label}") })
        }));
    }
    let skip = out.len().saturating_sub(MAX_EARLIER_CHECKS);
    out.split_off(skip)
}

/// What the user typed, when a transcript entry is a message of theirs, as Claude Code
/// (type user, its text), Codex (a user message's input_text), Gemini CLI (type user, its
/// parts' text) or Antigravity (type USER_INPUT, in a tag of its own) keep it. What an agent adds as if the user said it (tool results,
/// context in tags, a skill's text, a summary, Corral's own review) isn't theirs. A command
/// they typed (Claude Code's /name and its arguments, which it keeps in tags) is.
pub(crate) fn user_words(e: &Value) -> Option<String> {
    // Claude Code keeps a skill's text, a compaction's summary and other sessions' messages
    // as the user's, marked as its own.
    if e.get("isMeta") == &Value::Bool(true) || e.get("isCompactSummary") == &Value::Bool(true) {
        return None;
    }
    if e.get("type").str() == Some("USER_INPUT") {
        // Next to the words, in other tags, what Antigravity adds: the time, your settings.
        let (_, rest) = e.get("content").str().filter(|_| e.get("source").str() == Some("USER_EXPLICIT"))?.split_once("<USER_REQUEST>")?;
        let words = rest.split("\n</USER_REQUEST>").next().unwrap_or(rest).trim();
        return (!words.is_empty()).then(|| words.to_string());
    }
    let content = if e.get("type").str() == Some("user") && e.get("message").get("role").str() == Some("user") {
        e.get("message").get("content")
    } else if e.get("payload").get("type").str() == Some("message") && e.get("payload").get("role").str() == Some("user") {
        e.get("payload").get("content")
    } else if e.get("type").str() == Some("user") && e.get("message").is_null() {
        e.get("content")
    } else {
        return None;
    };
    let text = match content {
        Value::Str(s) => s.clone(),
        Value::Arr(parts) => {
            if parts.iter().any(|p| p.get("type").str() == Some("tool_result")) {
                return None;
            }
            // Gemini CLI's parts have no type.
            parts.iter().filter(|p| matches!(p.get("type").str(), Some("text" | "input_text") | None))
                .filter_map(|p| p.get("text").str()).collect::<Vec<_>>().join("\n")
        }
        _ => return None,
    };
    let t = text.trim();
    if t.starts_with("<command-") {
        return typed_command(t);
    }
    // Corral's review, as a Claude Code that doesn't mark it as its own keeps it.
    let corral = t.strip_prefix("Stop hook feedback:").unwrap_or(t).trim_start().starts_with("[corral]");
    (!t.is_empty() && !t.starts_with('<') && !corral && !t.starts_with("# AGENTS.md")).then(|| t.to_string())
}

/// A command the user typed, as "/name its arguments", from Claude Code's tags:
/// <command-name>/name</command-name> and <command-args>its arguments</command-args>.
fn typed_command(t: &str) -> Option<String> {
    let inside = |tag: &str| {
        let (open, close) = (format!("<{tag}>"), format!("</{tag}>"));
        let start = t.find(&open)? + open.len();
        let len = t[start..].find(&close)?;
        Some(t[start..start + len].trim())
    };
    let name = inside("command-name").filter(|n| n.starts_with('/') && !n.contains(char::is_whitespace))?;
    Some(match inside("command-args").filter(|a| !a.is_empty()) {
        Some(args) => format!("{name} {args}"),
        None => name.to_string(),
    })
}

/// The reviewer's role for a turn, the same every time.
const SYSTEM: &str = "You review the decisions an agent made in a data analysis, in the code it ran in the user's live \
session or in its own shell to answer the user's request, before it tells the user what it found. You did not write it and you never saw \
the agent's conversation: you have only the user's request and what Corral recorded about the code it ran. You \
can't run code. Judge each decision for what the code computes: whether it suits the data and the request. Looking at \
data (names, counts, a few rows, a summary) is not a decision. The verdicts: wrong, when the decision changes a result \
or how it reads, and the evidence shows it; doubtful, when it may, and what you have can't settle it; holds, when it \
suits the request and the data as far as you can see; cannot_tell, when nothing here bears on it. Call a decision \
wrong only when the record shows it. When a verdict rests on something you assume that neither the code nor the \
request states (a scale, a threshold, a period, what the data covers), it is doubtful at most, and why names the \
assumption. A doubt needs a reason in the code, the record or the request: that the record doesn't show some property \
of the data (how a column is coded, missing or placeholder values nothing here points to) is not one by itself. \
Objects made before this turn are in the session too, and their code isn't here: don't count what you can't see as an \
error. How results are presented, statistics a report could add, and general advice are not concerns: leave them out, \
or say them in the summary. Answer only with the JSON the schema asks for.";

/// What the reviewer is told of a turn: the request, each block with its lines numbered and
/// what Corral recorded of it, and what to answer.
/// `here`: where the console's code runs, which the scripts its blocks run are read from
/// (None: none is read).
pub(crate) fn brief(request: Option<&str>, blocks: &[Value], shells: &[Shell], here: Option<&Path>, restricted: bool, earlier: &Earlier, loaded: &[Loaded]) -> String {
    let mut b = String::from("# What the user asked\n\n");
    match request {
        Some(r) => b += &format!("{r}\n"),
        None => b += "Corral doesn't have the user's words for this turn: judge by the code.\n",
    }
    if !earlier.words.is_empty() {
        b += "\n# What the user said before, in this conversation\n\nTheir earlier messages, oldest first (long ones cut). They can state a choice \
this turn's code makes (a filter, a threshold, a period, a reading): a choice they stated isn't an assumption.\n";
        for w in &earlier.words {
            b += &format!("- {w}\n");
        }
    }
    if let Some(d) = &earlier.decided {
        b += &crate::decisions::section(d, "what the user asked or said here chooses something else");
    }
    let shown = shown_blocks(blocks);
    let fits = code_fits(&shown);
    if blocks.is_empty() {
        b += "\n# What the agent ran\n\nThe agent ran no code in the user's live session (corral eval) this turn: what it ran in its own shell is below.\n";
    } else {
        b += &format!("\n# What the agent ran\n\nThe agent ran these {} block(s) of code in the user's live session (corral eval), in this order. \
Each block's lines are numbered.\n", shown.len());
        if shown.iter().any(|e| crate::audit::is_job(e)) {
            b += "One marked as a job (corral run) ran in a process of its own, apart from the session: it had none of the session's objects, and what it made isn't there, only in the files it wrote.\n";
        }
    }
    if blocks.len() > shown.len() {
        b += &format!("It ran {} earlier block(s) in this turn that aren't shown.\n", blocks.len() - shown.len());
    }
    for (i, e) in shown.iter().enumerate() {
        let lang = e.get("lang").str().unwrap_or("r");
        let language = match lang { "python" => "Python", "sql" => "SQL", _ => "R" };
        let code = e.get("code").str().unwrap_or("");
        let time = e.get("time").str().and_then(|t| t.get(11..)).unwrap_or("");
        let job = crate::audit::is_job(e);
        b += &format!("\n## Block {} ({language}, {time}{})\n\n", i + 1, if job { ", a job" } else { "" });
        if let Some(command) = e.get("ran").str() {
            b += &format!("`{}` ran this script:\n\n", crate::audit::one_line(command));
        }
        if fits[i] {
            b += &format!("```{lang}\n{}```\n", crate::review::numbered(code));
        } else {
            b += "Its code is past what the brief holds: you have only what Corral found and recorded of it.\n";
        }
        let kept = crate::kept::names_in(e.get("kept"));
        if !kept.is_empty() {
            b += &format!("As it ended, Corral saved these of its objects for the console, where `corral_kept(\"NAME\")` loads one as it was: {}.\n", kept.join(", "));
        }
        // What it did to the data and the files is below, as recorded.
        let found = named_decisions(e, here);
        if !found.is_empty() {
            b += "Corral found in it:\n";
            for f in &found {
                b += &format!("- {f}\n");
            }
        }
        let recorded = crate::audit::recorded_for_review(e, restricted);
        if !recorded.is_empty() {
            b += "What Corral recorded as it ran:\n";
            for r in recorded {
                b += &format!("- {r}\n");
            }
        }
        match e.get("status").str() {
            Some("error") => b += "It ended in an error.\n",
            Some("console ended") => b += "Its console ended while it ran.\n",
            Some("stopped") => b += "It was stopped before its end: what it wrote may be incomplete.\n",
            Some("running") => b += "Corral stopped seeing it before its end: it has no record of what it did.\n",
            Some("timeout") => b += "It was still running when corral eval stopped waiting for it, and has ended since: Corral has no record of what it did.\n",
            _ => {}
        }
        if job && e.get("waiter").str() == Some("gone") {
            b += "Nobody waited for its end, so the agent may not have seen all of its output.\n";
        } else if !job && !e.get("ended").is_null() && !crate::audit::open(e) {
            b += "corral eval stopped waiting for it before it ended, so the agent didn't get its output back then.\n";
        }
        if e.get("earlier_turn") == &Value::Bool(true) {
            b += "It started in an earlier turn, which wasn't reviewed while something in it was still running: the request above may be a later one.\n";
        }
    }
    if !loaded.is_empty() {
        b += "\n# Code the blocks load\n\nThe blocks load these files (with source(), sys.source(), runpy or an import, or by \
naming them, as a query read from a .sql file): the project's by their path in it, a script elsewhere by its full path. Each is as it is now, its lines numbered: one that changed after the block that loads it \
ran may not be what ran. A string or a comment that names a secret (a password, a token), or a string on a line that names one, \
is shown as \"…\". A function that nothing the blocks run \
names isn't shown: a line in its place says which lines and its name. What these files load in turn isn't here.\n";
        for l in loaded {
            let Some(code) = &l.code else { continue };
            let lang = match Path::new(&l.name).extension().and_then(|e| e.to_str()) { Some("py") => "python", Some("sql") => "sql", _ => "r" };
            let changed = if l.changed { "; changed after it ran" } else { "" };
            b += &format!("\n## {} (loaded in block {}{changed})\n\n```{lang}\n{code}```\n", l.name, l.block);
        }
        let past: Vec<String> = loaded.iter().filter(|l| l.code.is_none() && !l.secret).map(|l| format!("{} (block {})", l.name, l.block)).collect();
        if !past.is_empty() {
            b += &format!("\nPast what the brief holds, not shown: {}.\n", past.join(", "));
        }
        let secret: Vec<&str> = loaded.iter().filter(|l| l.secret).map(|l| l.name.as_str()).collect();
        if !secret.is_empty() {
            b += &format!("\nNot shown, since their names say they hold credentials: {}.\n", secret.join(", "));
        }
    }
    if !shells.is_empty() {
        b += "\n# What the agent ran in its own shell\n\nThe agent also ran these commands in its own shell, outside the user's session, \
in this order. Corral didn't see what they printed or whether they worked, and what they made isn't in the session. Under each one is the R \
or Python code it ran, its lines numbered: a script as it was when the turn ended, and code given to the command. A string or a comment \
that names a secret (a password, a token), or a string on a line that names one, is shown as \"…\".\n";
        for (i, s) in shells.iter().enumerate() {
            b += &format!("\n## Shell {}\n\n```sh\n{}\n```\n", i + 1, s.command);
            if s.earlier_turn {
                b += "It ran in an earlier turn that Corral hadn't reviewed yet: the request above may be a later one.\n";
            }
            for c in &s.code {
                match &c.text {
                    Some(t) => b += &format!("\n### {}{}\n\n```{}\n{t}```\n", c.name, c.note.map(|n| format!(" ({n})")).unwrap_or_default(), c.lang),
                    None => b += &format!("\n### {}\n\nNot shown: {}.\n", c.name, c.note.unwrap_or("Corral doesn't have it")),
                }
            }
        }
    }
    if !earlier.concerns.is_empty() {
        b += "\n# Raised before in this project\n\nReviews of earlier turns in this project, in the last day, raised these concerns \
(oldest first, at the time of their review):\n";
        for c in &earlier.concerns {
            b += &format!("{c}\n");
        }
        if !earlier.checks.is_empty() {
            b += "\nChecks the project's sessions recorded since the first of them (stopifnot or assert, by the label the code gives them):\n";
            for c in &earlier.checks {
                b += &format!("{c}\n");
            }
        }
        b += "\nFor each decision of this turn that one of them is about, set raised_before to true. It is settled when what the user said \
or decided for the project decides it and this turn's code does what they chose, when a check recorded since holds and tests the fact the concern was about, or when a check whose label records the user's \
decision on it holds and tests that the code does what they chose: then the decision holds, and why says what settled it. A check that a \
computation does what was meant, with no decision of the user's in its label, doesn't settle whether it was the right choice. One still \
open keeps its verdict.\n";
    }
    let reply = if crate::i18n::es() { "Spanish" } else { "English" };
    b += &format!("\n# What to do\n\nFor each decision the agent's results rest on (a filter, a recode, a join, a denominator, a threshold, \
imputation, a sample, a model or a test), give:\n\
- decision: what it is, in a few words\n\
- lines: where, as \"block 2, lines 3-5\", or in a command of its own shell as \"shell 1, scripts/fit.R, lines 3-5\"\n\
- verdict: holds, doubtful, wrong or cannot_tell\n\
- why: one to three sentences, in {reply}, naming the evidence\n\
Leave check empty: Corral can't run checks on a turn.\n");
    if !earlier.concerns.is_empty() {
        b += "Set raised_before to true on a decision a concern raised before is about.\n";
    }
    b += &format!("Then summary: one sentence, in {reply}, on whether what the agent found can be told to the user as it is.\n");
    b
}

/// A file of the project's code that a block of the turn loads (crate::risk::code_files_named).
pub(crate) struct Loaded {
    /// Its path in the project.
    name: String,
    /// The first block that loads it, counted from 1 among those the brief shows.
    block: usize,
    /// What it says now, its lines numbered and secrets left out; none when it is past what
    /// the brief holds, or when its name says it holds credentials (`secret`).
    code: Option<String>,
    secret: bool,
    /// Whether it changed after that block ran.
    changed: bool,
}

/// The project's code files the shown blocks load, each once, block by block: those inside
/// `root` (followed through links), with what fits of their text. Without the functions
/// nothing in the blocks reaches: a project's helpers are long files a turn uses a little
/// of, and on a real project they were 52 of the 71 KB of a brief, for 7 functions of 30
/// (16 KB without the rest).
fn loaded_files(shown: &[&Value], root: &Path) -> Vec<Loaded> {
    let Ok(top) = std::fs::canonicalize(root) else { return Vec::new() };
    let mut out: Vec<Loaded> = Vec::new();
    let mut texts: Vec<Option<String>> = Vec::new();
    'blocks: for (i, e) in shown.iter().enumerate() {
        let (files, modules) = crate::risk::code_files_named(e.get("code").str().unwrap_or(""), e.get("lang").str().unwrap_or("r"));
        // A module is a .py file, or a folder with __init__.py, from the project's top.
        let modules = modules.into_iter().flat_map(|m| {
            let p = m.replace('.', "/");
            [format!("{p}.py"), format!("{p}/__init__.py")]
        });
        for p in files.into_iter().chain(modules) {
            // As the classifier finds it: from the project, by its full path, or from home (~/).
            let Some(path) = crate::risk::resolve_path(Some(root), &p) else { continue };
            let Ok(real) = std::fs::canonicalize(&path) else { continue };
            // In the project by its path there; a script outside it by its full path.
            let name = match real.strip_prefix(&top) {
                Ok(n) => n.display().to_string(),
                Err(_) if crate::risk::readable_outside(&real) => crate::audit::project_of(&real),
                Err(_) => continue,
            };
            let Ok(meta) = std::fs::metadata(&real) else { continue };
            if !meta.is_file() || out.iter().any(|l| l.name == name) {
                continue;
            }
            if out.len() >= MAX_LOADED_LISTED {
                break 'blocks;
            }
            let changed = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).is_some_and(|d| {
                let (y, mo, dd, h, mi, s) = env::local_at(d.as_secs() as i64);
                e.get("time").str().is_some_and(|ran| format!("{y:04}-{mo:02}-{dd:02} {h:02}:{mi:02}:{s:02}").as_str() > ran)
            });
            let secret = crate::review::secret_file(&name);
            texts.push((!secret && meta.len() <= MAX_LOADED_READ).then(|| std::fs::read(&real).ok()).flatten().map(|b| String::from_utf8_lossy(&b).into_owned()));
            out.push(Loaded { name, block: i + 1, code: None, secret, changed });
        }
    }
    // Which functions the blocks reach depends on every file: one can call another's.
    let is = |l: &Loaded, ext: &str| l.name.to_ascii_lowercase().ends_with(ext);
    let blocks: Vec<(&str, bool)> = shown.iter().map(|e| (e.get("code").str().unwrap_or(""), e.get("lang").str() == Some("python"))).collect();
    let files: Vec<(&str, bool)> = out.iter().zip(&texts)
        .map(|(l, t)| (t.as_deref().filter(|_| !is(l, ".sql")).unwrap_or(""), is(l, ".py"))).collect();
    let unused = crate::risk::unused_functions(&blocks, &files);
    let (mut left, mut held) = (MAX_LOADED_BYTES, 0);
    for ((l, text), unused) in out.iter_mut().zip(&texts).zip(&unused) {
        let Some(text) = text.as_ref().filter(|_| held < MAX_LOADED_FILES) else { continue };
        let kept: usize = text.lines().enumerate().filter(|(i, _)| !unused.iter().any(|u| (u.first..=u.last).contains(&(i + 1)))).map(|(_, t)| t.len() + 1).sum();
        if kept > left {
            continue;
        }
        let code = crate::review::numbered_without(&crate::review::hide_secrets(text, is(l, ".sql")), unused).0;
        if code.len() <= left {
            left -= code.len();
            held += 1;
            l.code = Some(code);
        }
    }
    out
}

/// The blocks the brief shows: the turn's last MAX_BLOCKS.
fn shown_blocks(blocks: &[Value]) -> Vec<&Value> {
    blocks.iter().skip(blocks.len().saturating_sub(MAX_BLOCKS)).collect()
}

/// Which of the shown blocks' code the brief holds: the latest first, so a long block
/// early in the turn doesn't keep out the ones after it, where the answer usually is.
fn code_fits(shown: &[&Value]) -> Vec<bool> {
    let mut left = MAX_CODE_BYTES;
    let mut fits = vec![false; shown.len()];
    for (i, e) in shown.iter().enumerate().rev() {
        let n = e.get("code").str().unwrap_or("").len();
        if n <= left {
            left -= n;
            fits[i] = true;
        }
    }
    fits
}

/// How many of a turn's blocks the reviewer doesn't get all the code of: past MAX_BLOCKS,
/// past the code budget, or cut by numbered.
fn unseen(blocks: &[Value]) -> usize {
    let shown = shown_blocks(blocks);
    let cut = |e: &Value| crate::review::numbered_cut(e.get("code").str().unwrap_or("")).1;
    blocks.len() - shown.len() + shown.iter().zip(code_fits(&shown)).filter(|(e, fits)| !fits || cut(e)).count()
}

/// The review of a turn's blocks, recorded and audited.
/// The folders a turn's review uses: the project, which its rules, the concerns raised
/// before and the audit log come from, and where the console's code runs, which the files
/// its blocks load are found from. The same unless the console moved; no `here` when the
/// console ended before the turn did, and then no file is read for the blocks.
#[derive(Clone, Copy)]
struct Folders<'a> {
    project: &'a Path,
    here: Option<&'a Path>,
}

fn review_turn(blocks: &[Value], shells: &[Shell], folders: Folders, request: Option<&str>, agent: &str, transcript: Option<&Path>, log: &str) -> Value {
    let (root, here) = (folders.project, folders.here);
    let dir = crate::verify::verify_dir();
    let _ = std::fs::create_dir_all(&dir);
    env::make_private(&dir);
    let id = crate::verify::sortable_id();
    let file = dir.join(format!("turn-{id}.json"));
    let rules = crate::profile::folder_rules(root);
    let restricted = rules.sensitive || rules.output != "full";
    let started = Instant::now();
    let earlier = Earlier::of(blocks, root, transcript, log, &dir, restricted);
    let loaded = here.map(|h| loaded_files(&shown_blocks(blocks), h)).unwrap_or_default();
    let brief = brief(request, blocks, shells, here, restricted, &earlier, &loaded);
    let reviewer = crate::review::Reviewer::chosen();
    let mut record = obj(vec![
        ("turn_review", 1.0.into()),
        ("id", id.as_str().into()),
        ("time", now_text().into()),
        ("root", root.display().to_string().into()),
        ("agent", agent.into()),
        ("agent_pane", std::env::var("HERDR_PANE_ID").ok().map(Value::from).unwrap_or(Value::Null)),
        ("blocks", Value::Arr(blocks.iter().map(|e| e.get("time").clone()).collect())),
        ("jobs", Value::Arr(blocks.iter().filter(|e| crate::audit::is_job(e)).map(|e| e.get("request").clone()).collect())),
        ("unseen", (unseen(blocks) as f64).into()),
        ("shell", (shells.len() as f64).into()),
        ("reviewed_for", Value::Arr(review_reasons(blocks, here).into_iter().chain(shell_reasons(shells)).map(Value::from).collect())),
        ("restricted", restricted.into()),
        ("earlier", obj(vec![("words", (earlier.words.len() as f64).into()), ("concerns", (earlier.concerns.len() as f64).into()),
                             ("checks", (earlier.checks.len() as f64).into()), ("decided", earlier.decided.is_some().into())])),
        ("loaded", Value::Arr(loaded.iter().filter(|l| l.code.is_some()).map(|l| l.name.as_str().into()).collect())),
        ("review_file", file.display().to_string().into()),
        ("brief", brief.as_str().into()),
    ]);
    let ask_dir = dir.join(format!("turn-{id}-ask"));
    let mut kept: Vec<String> = Vec::new();
    let schema = if earlier.concerns.is_empty() { crate::review::SCHEMA } else { crate::review::SCHEMA_EARLIER };
    let answer = crate::review::ask_with(&reviewer, SYSTEM, schema, &brief, &ask_dir, &mut kept);
    let _ = std::fs::remove_dir_all(&ask_dir);
    if !kept.is_empty() {
        record.set("agy_kept", Value::Arr(kept.into_iter().map(Value::from).collect()));
    }
    let mut model = reviewer.model.clone();
    match answer {
        Err(e) => {
            record.set("outcome", "couldn't review".into());
            record.set("why", e.into());
        }
        Ok(a) => {
            model = a.model.clone().or(model);
            let count = |v: &str| a.decisions.iter().filter(|d| d.verdict == v).count();
            let (problems, doubts) = (count("wrong"), count("doubtful"));
            record.set("decisions", Value::Arr(a.decisions.iter().map(|d| {
                let mut v = obj(vec![
                    ("decision", d.decision.as_str().into()), ("lines", d.lines.as_str().into()),
                    ("verdict", d.verdict.as_str().into()), ("why", d.why.as_str().into()),
                ]);
                if d.raised_before {
                    v.set("raised_before", true.into());
                }
                v
            }).collect()));
            // Whether the loop settles what it raised: concerns raised before that are still
            // open, and those this turn's review saw settled.
            if !earlier.concerns.is_empty() {
                let again = |held: bool| a.decisions.iter().filter(|d| d.raised_before && (d.verdict == "holds") == held && d.verdict != "cannot_tell").count();
                record.set("repeats", (again(false) as f64).into());
                record.set("settled", (again(true) as f64).into());
            }
            record.set("summary", a.summary.as_str().into());
            record.set("problems", (problems as f64).into());
            record.set("doubts", (doubts as f64).into());
            record.set("concerns", ((problems + doubts) as f64).into());
            record.set("outcome", (if problems + doubts > 0 { "concerns" } else { "no concerns" }).into());
            record.set("cost_usd", a.cost.map(|c| Value::from((c * 10000.0).round() / 10000.0)).unwrap_or(Value::Null));
            record.set("tokens", a.tokens.map(Value::from).unwrap_or(Value::Null));
        }
    }
    record.set("reviewer", obj(vec![("tool", reviewer.name().into()), ("model", model.map(Value::from).unwrap_or(Value::Null))]));
    record.set("seconds", ((started.elapsed().as_secs_f64() * 10.0).round() / 10.0).into());
    let _ = env::write_private(&file, record.to_json_pretty(2).as_bytes());
    let mut line = obj(vec![
        ("decision", "reviewed".into()),
        ("lang", "turn".into()),
        ("agent_pane", record.get("agent_pane").clone()),
        ("workspace", env::current_workspace().map(Value::from).unwrap_or(Value::Null)),
        ("file", root.display().to_string().into()),
        ("project", crate::audit::project_of(root).into()),
        ("outcome", record.get("outcome").clone()),
        ("concerns", record.get("concerns").clone()),
        ("review", file.display().to_string().into()),
        ("reviewer", record.get("reviewer").get("tool").clone()),
        ("model", record.get("reviewer").get("model").clone()),
        ("cost_usd", record.get("cost_usd").clone()),
        ("tokens", record.get("tokens").clone()),
        ("blocks", (blocks.len() as f64).into()),
        ("asked_by", "end of turn".into()),
    ]);
    if !shells.is_empty() {
        line.set("shell", (shells.len() as f64).into());
    }
    for k in ["repeats", "settled"] {
        if !record.get(k).is_null() {
            line.set(k, record.get(k).clone());
        }
    }
    crate::audit::record(line);
    record
}

/// Who reviewed, as the review's lines say it: "claude, opus" or "agy, gemini-4-neon-high".
fn who(r: &Value) -> String {
    let tool = r.get("reviewer").get("tool").str().unwrap_or("claude");
    let tool = if tool == "custom" { tr("your command", "tu comando") } else { tool };
    match r.get("reviewer").get("model").str() {
        Some(m) => format!("{tool}, {m}"),
        None => tool.to_string(),
    }
}

/// The review's decisions with a concern, one per line.
fn concern_lines(r: &Value) -> Vec<String> {
    r.get("decisions").arr().iter().filter_map(|d| {
        let word = match d.get("verdict").str()? {
            "wrong" => tr("✗ wrong", "✗ equivocado"),
            "doubtful" => tr("? doubtful", "? dudoso"),
            _ => return None,
        };
        let lines = d.get("lines").str().filter(|l| !l.is_empty()).map(|l| format!(" ({l})")).unwrap_or_default();
        let before = if d.get("raised_before") == &Value::Bool(true) { tr(", raised before", ", planteado antes") } else { "" };
        Some(format!("  {word}{before}: {}{lines}: {}", d.get("decision").str().unwrap_or(""), d.get("why").str().unwrap_or("")))
    }).collect()
}

/// The hook's answer: a block that gives the agent the review when it has concerns, else a
/// line for the user (every one of these agents shows a systemMessage).
pub(crate) fn answer_for_agent(r: &Value) -> Value {
    let problems = r.get("problems").num().unwrap_or(0.0) as usize;
    let doubts = r.get("doubts").num().unwrap_or(0.0) as usize;
    let who = who(r);
    let unseen = match r.get("unseen").num().unwrap_or(0.0) as usize {
        0 => String::new(),
        n => trf!(" It didn't get all the code of {n} block(s), too long for the review.", " No recibió todo el código de {n} bloque(s), demasiado largo para la revisión."),
    };
    let approved = r.get("approved_before").arr().iter().filter_map(Value::str).collect::<Vec<_>>().join(", ");
    let told = if approved.is_empty() { String::new() } else {
        trf!(" You had approved {approved} before this review: it is now in that approval and its manifest.",
             " Habías aprobado {approved} antes de esta revisión: ya quedó en esa aprobación y su manifiesto.")
    };
    match r.get("outcome").str() {
        Some("concerns") => {
            let found = crate::review::found(problems, doubts);
            // What the agent ran in its own shell isn't in the user's session: it is fixed and
            // checked where it ran.
            let shell = r.get("shell").num().unwrap_or(0.0) > 0.0;
            let mut reason = if shell {
                trf!("[corral] Corral reviewed this turn before you answer: a second agent ({who}), with clean context, read the code you ran, with corral eval and in your own shell, and what Corral recorded of it. It found {found}:",
                     "[corral] Corral revisó este turno antes de que respondas: un segundo agente ({who}), con contexto limpio, leyó el código que corriste, con corral eval y en tu propia terminal, y lo que Corral registró de él. Encontró {found}:")
            } else {
                trf!("[corral] Corral reviewed this turn before you answer: a second agent ({who}), with clean context, read the code you ran with corral eval and what Corral recorded of it. It found {found}:",
                     "[corral] Corral revisó este turno antes de que respondas: un segundo agente ({who}), con contexto limpio, leyó el código que corriste con corral eval y lo que Corral registró de él. Encontró {found}:")
            };
            for l in concern_lines(r) {
                reason += &format!("\n{l}");
            }
            reason += "\n";
            if shell {
                reason += tr("What a command of your own shell made isn't in the user's session: fix a problem found there in the script and run it again, and check a doubt on what it wrote, not in the session. ",
                             "Lo que hizo un comando de tu propia terminal no está en la sesión del usuario: corrige un problema encontrado ahí en el script y vuelve a correrlo, y comprueba una duda sobre lo que escribió, no en la sesión. ");
            }
            reason += if problems > 0 {
                tr("Fix each problem in the user's session with corral eval, or, when the record misled the reviewer, say why the decision holds; settle each doubt you can with a short check there. Then tell the user, in a few lines, what the review found (each problem and each doubt) and what you did. Corral won't review this turn again.",
                   "Corrige cada problema en la sesión del usuario con corral eval, o, si el registro confundió al revisor, di por qué la decisión se sostiene; resuelve cada duda que puedas con una comprobación corta ahí. Luego cuéntale al usuario, en pocas líneas, lo que encontró la revisión (cada problema y cada duda) y lo que hiciste. Corral no revisará de nuevo este turno.")
            } else {
                tr("Settle each doubt you can with a short check in the user's session (corral eval), and change nothing unless a check shows a mistake. Then tell the user, in a few lines, each doubt and what the check showed, or what would settle it. Corral won't review this turn again.",
                   "Resuelve cada duda que puedas con una comprobación corta en la sesión del usuario (corral eval), y no cambies nada salvo que una comprobación muestre un error. Luego cuéntale al usuario, en pocas líneas, cada duda y lo que mostró la comprobación, o qué la resolvería. Corral no revisará de nuevo este turno.")
            };
            let repeats = r.get("repeats").num().unwrap_or(0.0) as usize;
            if repeats > 0 {
                reason += &trf!(" {repeats} of them came up in an earlier review too and are still open: rather than explain one again, ask the user to decide it, saying in a line what it changes.",
                                " {repeats} ya salieron en una revisión anterior y siguen abiertos: en vez de explicar uno de nuevo, pídele al usuario que lo decida, diciendo en una línea qué cambia.");
            }
            // What the user decides goes in the project's DECISIONS.md, which every review reads
            // from then on, in this conversation or another.
            reason += tr(" When the user decides one, run corral decide \"what they chose, and why\": they confirm it in a popup, and every later review of this project reads it.",
                         " Cuando el usuario decida uno, ejecuta corral decide \"lo que eligió, y por qué\": lo confirma en una ventana, y cada revisión posterior de este proyecto lo lee.");
            if !approved.is_empty() {
                reason += &trf!(" The user approved what the run of {approved} left before this review, which is now in that approval and its manifest: tell them which of these could change it. If something has to be fixed, run it again (corral run) and ask them again (corral approve --job).",
                                " El usuario aprobó lo que dejó la corrida de {approved} antes de esta revisión, que ya quedó en esa aprobación y su manifiesto: dile cuáles de estos puntos podrían cambiarlo. Si hay que corregir algo, vuelve a correrlo (corral run) y pídeselo de nuevo (corral approve --job).");
            }
            reason += &unseen;
            let again = match repeats {
                0 => String::new(),
                n => trf!(" ({n} raised before)", " ({n} planteados antes)"),
            };
            let shown = trf!("Corral reviewed this turn ({who}): {found}{again}; the agent answers them.", "Corral revisó este turno ({who}): {found}{again}; el agente los atiende.") + &told + &unseen;
            env::toast(tr("Turn reviewed", "Turno revisado"), &shown);
            obj(vec![("decision", "block".into()), ("reason", reason.into()), ("systemMessage", shown.into())])
        }
        Some("no concerns") => obj(vec![("systemMessage", (trf!("Corral reviewed this turn ({who}): no concerns.", "Corral revisó este turno ({who}): sin reparos.") + &told + &unseen).into())]),
        _ => {
            let why = r.get("why").str().unwrap_or("");
            let mut shown = trf!("Corral couldn't review this turn: {why}.", "Corral no pudo revisar este turno: {why}.");
            for id in r.get("agy_kept").arr().iter().filter_map(Value::str) {
                shown += &trf!(" agy kept the review's conversation: agy conversations clean -y {id}", " agy guardó la conversación de la revisión: agy conversations clean -y {id}");
            }
            env::toast(tr("Turn not reviewed", "Turno sin revisar"), &shown);
            obj(vec![("systemMessage", shown.into())])
        }
    }
}

/// `corral _turn-review --entries FILE`: the review of blocks given as audit log lines,
/// printed as JSON: how the benchmark measures it. Yours to run, as a review is.
fn from_entries(args: &[String], at: usize) -> Result<(), String> {
    if crate::theme::agent_caller() {
        return Err(tr("a review is the user's to start", "una revisión la inicia el usuario").into());
    }
    let opt = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let file = args.get(at + 1).ok_or(usage())?;
    let text = std::fs::read_to_string(file).map_err(|e| format!("{file}: {e}"))?;
    // The blocks, and what the agent ran in its own shell (`outside` lines).
    let (shell, blocks): (Vec<Value>, Vec<Value>) = crate::audit::joined(text.lines().filter_map(|l| crate::json::parse(l).ok()).collect())
        .into_iter().partition(|e| e.get("decision").str() == Some("outside"));
    let shell: Vec<Value> = shell.into_iter().filter(ran_code).collect();
    let root = opt("--root").map(PathBuf::from).or_else(|| std::env::current_dir().ok()).unwrap_or_default();
    if crate::profile::local_only(Some(&root)) || in_sensitive_session(&blocks) || in_sensitive_session(&shell) {
        return Err(tr("this project or session is sensitive: Corral makes no connections for it", "este proyecto o sesión es sensible: Corral no hace conexiones para él").into());
    }
    // The request given, else the transcript's last message of the user's, as the hook takes it.
    let transcript = opt("--transcript").map(PathBuf::from);
    let request = opt("--request").or_else(|| transcript.as_deref().and_then(|t| last_user_message(&transcript_turn(t))));
    let shells = shell_runs(&shell, &root, read_kept);
    let blocks: Vec<Value> = blocks.iter().map(|e| with_script(e, read_kept)).collect();
    let mut r = review_turn(&blocks, &shells, Folders { project: &root, here: Some(&root) }, request.as_deref(), "entries", transcript.as_deref(), &log_tail());
    r.set("needed", (needs_review(&blocks, Some(&root)) || !shell_reasons(&shells).is_empty()).into());
    println!("{}", r.to_json_pretty(2));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(time: &str, pane: &str, lang: &str, code: &str, extra: &str) -> String {
        let code = crate::json::Value::from(code).to_json();
        let status = if extra.contains("\"status\"") { "" } else { r#","status":"ok""# };
        format!(r#"{{"time":"{time}","decision":"ran","lang":"{lang}","agent_pane":"{pane}","code":{code}{status}{extra}}}"#)
    }

    /// A turn is the pane's own blocks that ran after the last one ended; the other panes',
    /// Corral's own lines and requests that never ran aren't in it. One still running when
    /// corral eval stopped waiting is.
    #[test]
    fn a_turn_is_what_the_pane_ran_since_the_last() {
        let log = [
            entry("2026-12-10 10:00:00", "w1:p1", "r", "old <- 1", ""),
            entry("2026-12-10 10:05:00", "w1:p1", "r", "d <- read.csv('d.csv')", ""),
            entry("2026-12-10 10:05:01", "w1:p2", "r", "other <- 1", ""),
            r#"{"time":"2026-12-10 10:05:02","decision":"reviewed","lang":"review","agent_pane":"w1:p1"}"#.to_string(),
            entry("2026-12-10 10:05:03", "w1:p1", "python", "x = 1", r#","status":"expired""#),
            entry("2026-12-10 10:05:04", "w1:p1", "r", "fit <- glmer(y ~ x + (1 | g), d)", r#","status":"timeout""#),
            entry("2026-12-10 10:05:05", "w1:p1", "sql", "select 1", ""),
        ].join("\n");
        let codes = |blocks: Vec<Value>| blocks.iter().map(|e| e.get("code").str().unwrap_or("").to_string()).collect::<Vec<_>>();
        assert_eq!(codes(turn_blocks(&log, "w1:p1", "2026-12-10 10:00:00", None)), ["d <- read.csv('d.csv')", "fit <- glmer(y ~ x + (1 | g), d)", "select 1"]);
        assert!(turn_blocks(&log, "w1:p1", "2026-12-10 10:05:05", None).is_empty());
        // After the line that ended the last turn, by the log's order, even when the clocks
        // went back an hour since; without it in the log, by time.
        let ended = entry("2026-12-10 23:50:00", "w1:p1", "r", "names(d)", "");
        let back = format!("{log}\n{ended}\n{}", entry("2026-12-10 23:10:00", "w1:p1", "r", "d <- subset(d, age > 18)", ""));
        assert_eq!(codes(turn_blocks(&back, "w1:p1", "2026-12-10 23:50:00", Some(&ended))), ["d <- subset(d, age > 18)"]);
        assert!(turn_blocks(&back, "w1:p1", "2026-12-10 23:50:00", Some("{\"gone\":1}")).is_empty());
    }

    /// Antigravity's hook and transcript, as its 1.6.0 writes them, read as the other agents'.
    #[test]
    fn antigravity_s_hook_is_read_as_the_others() {
        let dir = std::env::temp_dir().join(format!("corral-turn-agy-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let transcript = dir.join("transcript_full.jsonl");
        let user = |text: &str| obj(vec![("source", "USER_EXPLICIT".into()), ("type", "USER_INPUT".into()), ("content", format!(
            "<USER_REQUEST>\n{text}\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\nThe current local time is: 2026-12-17T17:46:52-03:00.\n</ADDITIONAL_METADATA>").into())]).to_json();
        let tool = |text: &str| obj(vec![("source", "MODEL".into()), ("type", "GENERIC".into()), ("content", format!("Created At: 2026-12-17T17:48:03-03:00\n{text}").into())]).to_json();
        let system = |text: &str| obj(vec![("source", "SYSTEM".into()), ("type", "SYSTEM_MESSAGE".into()), ("content", format!("<SYSTEM_MESSAGE>\n{text}\n</SYSTEM_MESSAGE>").into())]).to_json();
        let shell = |n: u8, command: &str| tool(&format!("Tool is running as a background task with task id: c1/task-{n}\nTask Description: {command}\nTask logs are available at: file:///tmp/task-{n}.log"));
        let ended = |who: &str| system(&format!("[Message] timestamp=2026-12-17T20:48:28Z sender={who} priority=MESSAGE_PRIORITY_HIGH content=finished"));
        let input = |extra: &str| crate::json::parse(&format!(r#"{{"conversationId":"c1","rootConversationId":"c1","cwd":"/p","terminationReason":"NO_TOOL_CALL","continuationActive":false,"fullyIdle":true,"lastUserInput":"and by month?","transcriptPath":"{}"{extra}}}"#, transcript.display())).unwrap();
        let with = |key: &str, v: Value| { let mut i = input(""); i.set(key, v); from_agy(&i) };

        std::fs::write(&transcript, [user("What share\nhas it?"), system("Stop hook blocked termination: [corral] Corral reviewed this turn"), user("and by month?")].join("\n")).unwrap();
        let read = from_agy(&input("")).unwrap();
        assert_eq!((read.get("cwd").str(), read.get("stop_hook_active")), (Some("/p"), &Value::Bool(false)));
        assert_eq!(request_of(&read).as_deref(), Some("and by month?"));
        assert_eq!(earlier_words(&transcript), ["What share has it?"]);
        // Without the request in the hook, the transcript's, and only the user's own words.
        assert_eq!(request_of(&with("lastUserInput", "".into()).unwrap()).as_deref(), Some("and by month?"));
        let added = r#"{"source":"SYSTEM","type":"USER_INPUT","content":"<USER_REQUEST>\nnot theirs\n</USER_REQUEST>"}"#;
        assert_eq!(user_messages(added), Vec::<String>::new());
        assert_eq!(with("continuationActive", true.into()).unwrap().get("stop_hook_active"), &Value::Bool(true));
        // A subagent's end, and a turn cut short, aren't a turn of the user's that ended.
        assert_eq!(with("conversationId", "c2".into()), None);
        for cut in ["ERROR", "USER_CANCELED", "MAX_INVOCATIONS"] {
            assert_eq!(with("terminationReason", cut.into()), None, "{cut}");
        }

        // What still runs: a command or a subagent whose message hasn't come.
        let running = |lines: &[String]| {
            std::fs::write(&transcript, lines.join("\n")).unwrap();
            in_background(&with("fullyIdle", false.into()).unwrap(), None)
        };
        let sub = tool("Created the following subagent:\n{\n  \"conversationId\": \"s1\",\n  \"workspaceUris\": []\n}");
        assert_eq!(running(&[user("go"), shell(1, "python3 fit.py"), shell(2, "corral eval 'x <- 1\ny <- 2'"), sub.clone()]), ["c1/task-1", "c1/task-2", "s1"]);
        assert_eq!(running(&[user("go"), shell(1, "python3 fit.py"), sub.clone(), ended("c1/task-1"), ended("s1"), shell(3, "Rscript b.R")]), ["c1/task-3"]);
        assert_eq!(running(&[user("go"), shell(1, "npm run dev")]), Vec::<String>::new(), "a server isn't waited for");
        assert_eq!(running(&[user("go"), shell(1, "python3 fit.py"), ended("c1/task-1")]), ["unnamed"], "something it doesn't name");
        assert_eq!(in_background(&from_agy(&input("")).unwrap(), None), Vec::<String>::new());

        // The answer has the two keys it takes, and none when there is nothing for the agent.
        let out = to_agy(&obj(vec![("decision", "block".into()), ("reason", "[corral] fix it".into()), ("systemMessage", "shown".into())])).unwrap();
        assert_eq!(out.to_json(), r#"{"decision":"continue","reason":"[corral] fix it"}"#);
        assert_eq!(to_agy(&obj(vec![("systemMessage", "no concerns".into())])), None);
        // What the user should know that its window can't show, the agent tells them.
        let heard = |r: &str| { let r = crate::json::parse(r).unwrap(); to_agy(&told_by_agent(answer_for_agent(&r), &r)).map(|o| o.get("reason").str().unwrap_or("").to_string()) };
        assert_eq!(heard(r#"{"outcome":"no concerns","problems":0,"doubts":0,"unseen":0}"#), None);
        let failed = heard(r#"{"outcome":"failed","why":"no reviewer installed"}"#).unwrap();
        assert!(failed.starts_with("[corral] ") && failed.contains("no reviewer installed") && failed.contains(tr("in one line", "en una línea")), "{failed}");
        assert!(heard(r#"{"outcome":"no concerns","problems":0,"doubts":0,"unseen":2}"#).unwrap().contains("2 b"));
        let found = heard(r#"{"outcome":"concerns","problems":1,"doubts":0,"unseen":0,"decisions":[{"decision":"a filter","verdict":"wrong","why":"w"}]}"#).unwrap();
        assert!(!found.contains(tr("in one line", "en una línea")) && found.contains("a filter"), "{found}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The mark keeps when the turn ended and the log's last line then; an old mark, or
    /// none, still gives a time.
    #[test]
    fn the_mark_keeps_the_time_and_the_last_line() {
        let dir = std::env::temp_dir().join(format!("corral-turn-mark-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let mark = dir.join("w1_p1");
        let line = r#"{"time":"2026-12-10 10:00:00","code":"a\tb"}"#;
        let waiting = r#"{"time":"2026-12-10 09:59:00","code":"fit <- lm(y ~ x, d)","status":"timeout"}"#;
        std::fs::write(&mark, format!("2026-12-10 10:00:01\n{line}\n{waiting}\n")).unwrap();
        let (since, last, w) = read_mark(&mark, "2026-12-10 11:00:00");
        assert_eq!((since.as_str(), last.as_deref()), ("2026-12-10 10:00:01", Some(line)));
        assert_eq!(w, [crate::json::parse(waiting).unwrap()]);
        std::fs::write(&mark, "2026-12-10 10:00:01").unwrap();
        assert_eq!(read_mark(&mark, "2026-12-10 11:00:00"), ("2026-12-10 10:00:01".into(), None, Vec::new()));
        std::fs::write(&mark, "2026-12-10 10:00:01\n\n").unwrap();
        assert_eq!(read_mark(&mark, "2026-12-10 11:00:00"), ("2026-12-10 10:00:01".into(), None, Vec::new()));
        assert_eq!(read_mark(&dir.join("none"), "2026-12-10 11:00:00"), ("2026-12-10 10:30:00".into(), None, Vec::new()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Code that ran in a sensitive session never goes to the reviewer.
    #[test]
    fn a_sensitive_session_s_code_isn_t_reviewed() {
        let e = |extra: &str| crate::json::parse(&entry("2026-12-10 10:00:00", "p", "r", "d <- subset(d, age > 18)", extra)).unwrap();
        assert!(in_sensitive_session(&[e(""), e(r#","sensitive":true"#)]));
        assert!(!in_sensitive_session(&[e(""), e(r#","session":"../../etc""#)]));
        // One that kept running, in a session Corral can't read now: where it went isn't known.
        assert!(in_sensitive_session(&[e(r#","session":"no-such-session-x1","status":"timeout""#)]));
        assert!(!in_sensitive_session(&[e(r#","session":"no-such-session-x1""#)]));
    }

    /// A block still running waits for a later turn; once it ended, that turn reviews it
    /// first, marked as an earlier turn's. One whose session is gone, or a day old, goes.
    #[test]
    fn a_block_still_running_waits_for_a_later_turn() {
        let b = |time: &str, code: &str| crate::json::parse(&entry(time, "p", "r", code, r#","status":"timeout""#)).unwrap();
        let now = "2026-12-11 10:00:00";
        let code = |v: &[Value]| v.iter().map(|e| e.get("code").str().unwrap_or("").to_string()).collect::<Vec<_>>();
        let ended = |e: &Value| e.get("code").str().is_some_and(|c| c.starts_with("done"));
        let alive = |e: &Value| !e.get("code").str().is_some_and(|c| c.contains("gone"));
        let waiting = vec![b("2026-12-11 09:00:00", "done_a <- 1"), b("2026-12-11 09:10:00", "running <- 1"),
                           b("2026-12-11 09:20:00", "gone <- 1"), b("2026-12-10 09:00:00", "old <- 1")];
        let (ready, still) = sort_out(waiting, vec![b(now, "done_b <- 1"), b(now, "new <- 1")], now, ended, alive);
        assert_eq!(code(&ready), ["done_a <- 1", "done_b <- 1"]);
        assert!(ready[0].get("earlier_turn") == &Value::Bool(true) && ready[1].get("earlier_turn").is_null());
        assert_eq!(code(&still), ["running <- 1", "new <- 1"]);
        // One that ends as it is looked at: running at the first look, over at the second.
        let looks = std::cell::Cell::new(0);
        let look = || { looks.set(looks.get() + 1); looks.get() };
        let (over, _) = sort_out(vec![b("2026-12-11 09:30:00", "ending <- 1")], Vec::new(), now, |_| look() > 1, |_| look() == 1);
        assert_eq!(code(&over), ["ending <- 1"]);
        let many: Vec<Value> = (0..MAX_WAITING + 5).map(|i| b(now, &format!("n{i} <- 1"))).collect();
        let (_, still) = sort_out(Vec::new(), many, now, ended, alive);
        assert_eq!(still.len(), MAX_WAITING);
        assert_eq!(still[0].get("code").str(), Some("n5 <- 1"));
        let earlier = brief(None, &ready, &[], Some(Path::new("/nonexistent-project")), false, &Earlier::default(), &[]);
        assert!(earlier.matches("started in an earlier turn").count() == 1, "{earlier}");
    }

    /// A turn that ended to wait for scripts is held while they end, one after another, and
    /// reviewed whole; one that never ends is let go at the next turn that finds it the same.
    #[test]
    fn a_turn_waits_for_what_the_agent_left_in_the_background() {
        let ids = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let mut h = Held::default();
        assert!(!h.waits(&[]));
        assert!(h.waits(&ids(&["a", "b"])));
        assert!(h.waits(&ids(&["b"])));
        assert!(!h.waits(&[]) && h.let_go.is_empty());
        // A server: waited for once, then let go, also when a script runs beside it.
        assert!(h.waits(&ids(&["server"])));
        assert!(!h.waits(&ids(&["server"])) && h.let_go == ["server"]);
        assert!(!h.waits(&ids(&["server"])));
        assert!(h.waits(&ids(&["server", "c"])));
        assert!(!h.waits(&ids(&["server"])));

        // What counts: code and subagents, not a build, nor a monitor.
        let input = crate::json::parse(r#"{"background_tasks":[
            {"id":"1","type":"shell","status":"running","command":"Rscript scripts/a.R > a.log 2>&1"},
            {"id":"2","type":"shell","status":"running","command":"npm run build"},
            {"id":"3","type":"subagent","status":"running","description":"look"},
            {"id":"4","type":"monitor","status":"running","command":"tail -f a.log"},
            {"id":"5","type":"shell","status":"running","command":"corral eval -f a.R"},
            {"id":"6","type":"shell","status":"running","command":"cd x && uv run python a.py"}]}"#).unwrap();
        assert_eq!(in_background(&input, Some(Path::new("/p"))), ["1", "3", "5", "6"]);
        assert!(in_background(&crate::json::parse("{}").unwrap(), None).is_empty());
    }

    /// The held turn goes through the mark and comes back once, first, as an earlier turn's
    /// only when the user has asked something else.
    #[test]
    fn a_held_turn_comes_back_with_the_one_that_goes_on() {
        let b = |time: &str, code: &str| crate::json::parse(&entry(time, "p", "r", code, "")).unwrap();
        let now = "2026-12-11 10:00:00";
        let held = || Held { request: Some("metrics".into()), tasks: vec!["a".into()], let_go: vec!["s".into()],
                             blocks: vec![b("2026-12-10 09:00:00", "old <- 1"), b("2026-12-11 09:00:00", "x <- 1")], shell: vec![] };
        let back = || {
            let mut waiting = vec![b(now, "running <- 1"), crate::json::parse(held().line().trim()).unwrap()];
            let h = Held::take(&mut waiting, now);
            assert_eq!(waiting.len(), 1);
            h
        };
        let code = |v: &[Value]| v.iter().map(|e| e.get("code").str().unwrap_or("").to_string()).collect::<Vec<_>>();
        let mut h = back();
        assert!(h.tasks == ["a"] && h.let_go == ["s"]);
        let (blocks, _) = h.with(vec![b(now, "y <- 2")], Vec::new(), Some("metrics"));
        assert_eq!(code(&blocks), ["x <- 1", "y <- 2"]);
        assert!(blocks.iter().all(|e| e.get("earlier_turn").is_null()) && h.blocks.is_empty());
        let (blocks, _) = back().with(vec![b(now, "y <- 2")], Vec::new(), Some("another thing"));
        assert!(blocks[0].get("earlier_turn") == &Value::Bool(true) && blocks[1].get("earlier_turn").is_null());
        assert_eq!(Held::default().line(), "");
    }

    /// A block still running when corral eval stopped waiting hasn't ended until its result
    /// is there; the others have.
    #[test]
    fn a_block_still_running_waits() {
        let e = |extra: &str| crate::json::parse(&entry("2026-12-10 10:00:00", "p", "r", "fit <- lm(y ~ x, d)", extra)).unwrap();
        assert!(run_ended(&e(""), "") && run_ended(&e(r#","status":"error""#), ""));
        assert!(!run_ended(&e(r#","status":"timeout""#), ""));
        assert!(!run_ended(&e(r#","status":"timeout","session":"no-such-session-x1","request":"101010-abcdef""#), ""));
        assert!(!run_ended(&e(r#","status":"timeout","session":"..","request":"x""#), ""));
    }

    /// Once the log has a block's end, the block has ended and is reviewed with what it did.
    #[test]
    fn a_block_s_end_comes_from_the_log() {
        let own = entry("2026-12-10 10:00:00", "p", "r", "fit <- lm(y ~ x, d)", r#","status":"timeout","session":"s1","request":"101010-abcdef""#);
        let end = |session: &str| format!(r#"{{"decision":"ended","session":"{session}","request":"101010-abcdef","status":"error","files":[{{"path":"fit.rds","change":"new","size":3}}],"time":"2026-12-10 10:20:00"}}"#);
        let e = crate::json::parse(&own).unwrap();
        assert!(!run_ended(&e, &format!("{own}\n{}", end("s2"))));
        let log = format!("{own}\n{}", end("s1"));
        assert!(run_ended(&e, &log));
        let e = with_end(e, &log);
        assert_eq!((e.get("status").str(), e.get("ended").str()), (Some("error"), Some("2026-12-10 10:20:00")));
        assert!(decisions_in(&e, None).contains(&"wrote fit.rds".to_string()));
    }

    /// A review only for a turn that did more than look: exploration costs nothing.
    #[test]
    fn only_a_decision_asks_for_a_review() {
        let root = Path::new("/nonexistent-project");
        let e = |code: &str, extra: &str| crate::json::parse(&entry("2026-12-10 10:00:00", "p", "r", code, extra)).unwrap();
        let py = |code: &str| crate::json::parse(&entry("2026-12-10 10:00:00", "p", "python", code, "")).unwrap();
        let explored = [e("d <- read.csv('d.csv')", r#","changes":[{"name":"d","before":null,"after":[100,3]}]"#),
                        e("names(d)\nhead(d)\nnrow(d)", ""), e("table(d$region)", ""), py("df.info()")];
        assert!(!needs_review(&explored, Some(root)));
        for code in ["d <- na.omit(d)", "fit <- lm(y ~ x, d)", "adults <- subset(d, age > 18)", "mean(d$income)", "d$z <- 1"] {
            assert!(needs_review(&[e(code, "")], Some(root)), "{code}");
        }
        assert!(needs_review(&[py("rate = cases / pop * 1e5")], Some(root)));
        let why = review_reasons(&[e("head(d)", ""), e("d <- na.omit(d)", "")], Some(root));
        assert!(why.len() == 2 && why.iter().all(|w| w.starts_with("block 2: ")) && why[1] == "block 2: more than looking", "{why:?}");
        // Rows dropped by what looks like looking show in the shapes; files written, too.
        assert!(needs_review(&[e("d <- head(d, 100)", r#","changes":[{"name":"d","before":[1000,3],"after":[100,3]}]"#)], Some(root)));
        assert!(needs_review(&[e("print(d)", r#","files":[{"path":"out/t.csv","change":"new","size":10}]"#)], Some(root)));
        // In a shared folder outside the project too, not in one for scratch work.
        assert!(needs_review(&[e("print(d)", r#","files":[{"path":"/mnt/shared/t.csv","change":"new","size":10}]"#)], Some(root)));
        assert!(!needs_review(&[e("print(d)", r#","files":[{"path":"/tmp/claude-1/scratchpad/t.csv","change":"new","size":10}]"#)], Some(root)));
        // Columns dropped by an index that looks like looking show there too.
        let dropped = e("d <- d[, 1:3]", r#","changes":[{"name":"d","before":[1000,7],"after":[1000,3]}]"#);
        assert!(crate::risk::only_looks("r", "d <- d[, 1:3]") && needs_review(std::slice::from_ref(&dropped), Some(root)));
        assert_eq!(review_reasons(&[dropped], Some(root)), ["block 1: columns of d changed"]);
        // One column kept as a vector: the record has no shape of a table after it.
        let vector = e("d <- d[,1]", r#","changes":[{"name":"d","before":[1000,7],"after":null}]"#);
        assert!(crate::risk::only_looks("r", "d <- d[,1]"));
        assert_eq!(review_reasons(&[vector], Some(root)), ["block 1: d isn't the table it was"]);
        let series = crate::json::parse(&entry("2026-12-10 10:00:00", "p", "python", "df = df['age']", r#","changes":[{"name":"df","before":[1000,7],"after":null}]"#)).unwrap();
        assert!(crate::risk::only_looks("python", "df = df['age']") && needs_review(&[series], Some(root)));
        assert!(!needs_review(&[e("x <- 1:3", r#","changes":[{"name":"x","before":null,"after":null}]"#)], Some(root)));
    }

    #[test]
    fn times_go_back_across_days() {
        assert_eq!(minutes_before("2026-12-10 10:20:05", 30), "2026-12-10 09:50:05");
        assert_eq!(minutes_before("2026-01-01 00:10:00", 30), "2025-12-31 23:40:00");
        assert_eq!(minutes_before("2024-03-01 00:00:00", 1440), "2024-02-29 00:00:00");
    }

    /// The request is what the user typed: Claude Code's and Codex's transcripts, without
    /// tool results, context in tags, or Corral's own review.
    #[test]
    fn the_request_is_the_user_s_last_message() {
        let claude = [
            r#"{"type":"user","message":{"role":"user","content":"What share of adults smoke?"}}"#,
            r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"Let me look."}]}}"#,
            r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","content":"ok"}]}}"#,
        ].join("\n");
        assert_eq!(last_user_message(&claude).as_deref(), Some("What share of adults smoke?"));
        let blocked = format!("{claude}\n{}", r#"{"type":"user","message":{"role":"user","content":"[corral] Corral reviewed this turn"}}"#);
        assert_eq!(last_user_message(&blocked).as_deref(), Some("What share of adults smoke?"));
        let codex = [
            r#"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"<environment_context>cwd</environment_context>"}]}}"#,
            r#"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"Fit the model by region"}]}}"#,
            r#"{"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Done"}]}}"#,
        ].join("\n");
        assert_eq!(last_user_message(&codex).as_deref(), Some("Fit the model by region"));
        // A skill's text, a compaction's summary or another session's message isn't theirs.
        let meta = format!("{claude}\n{}\n{}", r#"{"type":"user","isMeta":true,"message":{"role":"user","content":[{"type":"text","text":"Base directory for this skill: /x"}]}}"#,
                           r#"{"type":"user","isCompactSummary":true,"message":{"role":"user","content":"This session is being continued"}}"#);
        assert_eq!(last_user_message(&meta).as_deref(), Some("What share of adults smoke?"));
        let gemini = crate::json::parse(r#"{"prompt":"  Compare the two years  ","transcript_path":"/nonexistent"}"#).unwrap();
        assert_eq!(request_of(&gemini).as_deref(), Some("Compare the two years"));
        // A command the user typed is theirs, with its arguments: Claude Code keeps it in tags,
        // and the skill it loads after it as its own.
        let command = format!("{claude}\n{}\n{}",
            r#"{"type":"user","message":{"role":"user","content":"<command-message>metricas</command-message>\n<command-name>/metricas</command-name>\n<command-args>globales del 2026, mes a mes</command-args>"}}"#,
            r#"{"type":"user","isMeta":true,"message":{"role":"user","content":[{"type":"text","text":"Base directory for this skill: /p/.claude/skills/metricas"}]}}"#);
        assert_eq!(last_user_message(&command).as_deref(), Some("/metricas globales del 2026, mes a mes"));
        let bare = format!("{claude}\n{}", r#"{"type":"user","message":{"role":"user","content":"<command-message>panel</command-message>\n<command-name>/panel</command-name>"}}"#);
        assert_eq!(last_user_message(&bare).as_deref(), Some("/panel"));
        let neither = format!("{claude}\n{}", r#"{"type":"user","message":{"role":"user","content":"<command-name>not a command</command-name>"}}"#);
        assert_eq!(last_user_message(&neither).as_deref(), Some("What share of adults smoke?"));
        // Corral's review is never theirs, also where Claude Code doesn't mark it as its own.
        let fed_back = format!("{claude}\n{}", r#"{"type":"user","message":{"role":"user","content":"Stop hook feedback:\n[corral] Corral reviewed this turn"}}"#);
        assert_eq!(last_user_message(&fed_back).as_deref(), Some("What share of adults smoke?"));
    }

    /// The user's earlier messages are those before this turn's request, oldest first, the
    /// latest that fit, each on one line and cut.
    #[test]
    fn the_user_s_earlier_words_come_before_the_request() {
        let dir = crate::testdir::Gone::empty(std::env::temp_dir().join(format!("corral-turn-words-{}", std::process::id())));
        let path = dir.0.join("t.jsonl");
        let user = |t: &str| format!(r#"{{"type":"user","message":{{"role":"user","content":{}}}}}"#, Value::from(t).to_json());
        let mut lines: Vec<String> = (1..=12).map(|i| user(&format!("message {i}"))).collect();
        lines.insert(3, r#"{"type":"user","isMeta":true,"message":{"role":"user","content":"Stop hook feedback:\n[corral] reviewed"}}"#.into());
        lines.push(user(&format!("keep the 30% cutoff\n{}", "y".repeat(EARLIER_WORDS_CHARS))));
        lines.push(user("now the recall"));
        std::fs::write(&path, lines.join("\n") + "\n").unwrap();
        let words = earlier_words(&path);
        assert_eq!(words.len(), MAX_EARLIER_WORDS);
        assert_eq!(words[0], "message 4");
        assert!(words[MAX_EARLIER_WORDS - 1].starts_with("keep the 30% cutoff yyy") && words[MAX_EARLIER_WORDS - 1].ends_with(" […]"), "{words:?}");
        assert!(!words.iter().any(|w| w.contains("now the recall") || w.contains("[corral]")));
    }

    /// The concerns of earlier reviews in this project, of the last day and before this turn,
    /// oldest first; what held, other projects', and with values kept from agents, reviews
    /// made with full output, aren't. The checks since the first of them, from the project's
    /// sessions, but not this turn's blocks.
    #[test]
    fn a_brief_has_what_was_raised_before_and_the_checks_since() {
        let dir = crate::testdir::Gone::empty(std::env::temp_dir().join(format!("corral-turn-earlier-{}", std::process::id())));
        let root = Path::new("/work/oncology");
        let review = |id: &str, time: &str, root: &str, restricted: bool, decisions: &str| {
            std::fs::write(dir.0.join(format!("turn-{id}.json")),
                format!(r#"{{"time":"{time}","root":"{root}","restricted":{restricted},"decisions":[{decisions}]}}"#)).unwrap();
        };
        let wrong = r#"{"decision":"fn = 0 for M. Norte","verdict":"wrong","why":"keeps its vp, fp and vn"}"#;
        let holds = r#"{"decision":"join","verdict":"holds","why":"fine"}"#;
        let doubt = r#"{"decision":"30% cutoff","verdict":"doubtful","why":"not stated"}"#;
        review("20261212-120000-a", "2026-12-12 09:00:00", "/work/oncology", false, &format!("{wrong},{holds}"));
        review("20261212-130000-b", "2026-12-12 10:00:00", "/work/oncology", true, doubt);
        review("20261212-130500-c", "2026-12-12 10:05:00", "/work/other", false, doubt);
        review("20261210-120000-d", "2026-12-10 09:00:00", "/work/oncology", false, wrong);
        review("20261212-150000-e", "2026-12-12 12:00:00", "/work/oncology", false, wrong);
        std::fs::write(dir.0.join("review-20261212-120000-x.json"), "{}").unwrap();
        let (concerns, first) = earlier_concerns(&dir.0, root, "2026-12-11 11:00:00", "2026-12-12 11:00:00", false);
        assert_eq!(concerns, vec!["- 09:00 wrong: fn = 0 for M. Norte: keeps its vp, fp and vn".to_string(), "- 10:00 doubtful: 30% cutoff: not stated".into()]);
        assert_eq!(first.as_deref(), Some("2026-12-12 09:00:00"));
        let (only, _) = earlier_concerns(&dir.0, root, "2026-12-11 11:00:00", "2026-12-12 11:00:00", true);
        assert_eq!(only, vec!["- 10:00 doubtful: 30% cutoff: not stated".to_string()]);

        let project = crate::audit::project_of(root);
        let ran = |time: &str, pane: &str, project: &str, checks: &str| {
            format!(r#"{{"time":"{time}","decision":"ran","lang":"r","agent_pane":"{pane}","project":"{project}","code":"x","checks":[{checks}]}}"#)
        };
        let log = [
            ran("2026-12-12 08:00:00", "w1:p1", &project, r#"{"check":"before the first concern","ok":true}"#),
            ran("2026-12-12 09:30:00", "w1:p1", &project, r#"{"check":"sin_mn subtracts the 138 FN","ok":true},{"check":"one row per case","ok":false,"why":"value 52817"}"#),
            ran("2026-12-12 09:40:00", "w1:p1", "~/elsewhere", r#"{"check":"another project","ok":true}"#),
            ran("2026-12-12 09:50:00", "w1:p1", &project, r#"{"check":"a sensitive session's","ok":true}"#).replace(r#""code""#, r#""sensitive":true,"code""#),
            ran("2026-12-12 10:30:00", "w1:p2", &project, r#"{"check":"this turn's","ok":true}"#),
        ].join("\n");
        let block = crate::json::parse(&ran("2026-12-12 10:30:00", "w1:p2", &project, "")).unwrap();
        let checks = checks_since(&log, &project, "2026-12-12 09:00:00", "2026-12-12 11:00:00", std::slice::from_ref(&block));
        let p = |en: &str, es: &str| if crate::i18n::es() { es.to_string() } else { en.to_string() };
        assert_eq!(checks, vec![p("- 09:30 check held: sin_mn subtracts the 138 FN", "- 09:30 comprobación cumplida: sin_mn subtracts the 138 FN"),
                                p("- 09:30 check failed: one row per case", "- 09:30 comprobación fallida: one row per case")]);

        // The brief has the user's earlier words, what was raised and the checks, and asks
        // for raised_before; a brief with nothing from before is the one it was.
        let earlier = Earlier { decided: None, words: vec!["keep the 30% cutoff".into()], concerns, checks };
        let b = brief(Some("now the recall"), std::slice::from_ref(&block), &[], Some(root), false, &earlier, &[]);
        let (asked, words, ran_at, raised, todo) = (b.find("# What the user asked").unwrap(), b.find("# What the user said before").unwrap(),
            b.find("# What the agent ran").unwrap(), b.find("# Raised before in this project").unwrap(), b.find("# What to do").unwrap());
        assert!(asked < words && words < ran_at && ran_at < raised && raised < todo, "{b}");
        assert!(b.contains("- keep the 30% cutoff\n") && b.contains("- 09:00 wrong: fn = 0 for M. Norte") && b.contains("sin_mn subtracts the 138 FN"), "{b}");
        assert!(b.contains("a check whose label records the user's decision") && b.contains("Set raised_before to true"), "{b}");
        let plain = brief(Some("now the recall"), std::slice::from_ref(&block), &[], Some(root), false, &Earlier::default(), &[]);
        assert!(!plain.contains("said before") && !plain.contains("Raised before") && !plain.contains("raised_before"), "{plain}");
        assert!(plain.ends_with("can be told to the user as it is.\n"), "{plain}");
    }

    /// What the user decided about the project reaches the reviewer whatever its age, with no
    /// concern raised in the last day, and before the code it is judged by.
    #[test]
    fn a_brief_has_the_project_s_decisions_whatever_their_age() {
        let dir = crate::testdir::Gone::empty(std::env::temp_dir().join(format!("corral-turn-decided-{}", std::process::id())));
        let root = std::fs::canonicalize(&dir.0).unwrap();
        let block = crate::json::parse(r#"{"time":"2026-12-15 13:33:00","decision":"ran","lang":"r","agent_pane":"w1:p1","code":"d <- d[d$pool, ]"}"#).unwrap();
        let of = || Earlier::of(std::slice::from_ref(&block), &root, None, "", &root.join("reviews"), false);
        let without = brief(Some("the coverage"), std::slice::from_ref(&block), &[], Some(&root), false, &of(), &[]);
        assert!(!without.contains("decided in this project"), "{without}");
        std::fs::write(root.join(crate::decisions::FILE), "# Decisions\n\n- 2025-03-01: the coverage runs on the whole series\n").unwrap();
        let earlier = of();
        assert!(earlier.concerns.is_empty() && earlier.checks.is_empty());
        let b = brief(Some("the coverage"), std::slice::from_ref(&block), &[], Some(&root), false, &earlier, &[]);
        let (asked, decided, ran) = (b.find("# What the user asked").unwrap(), b.find("# What the user decided in this project").unwrap(), b.find("# What the agent ran").unwrap());
        assert!(asked < decided && decided < ran && b.contains("```md\n- 2025-03-01: the coverage runs on the whole series\n```\n"), "{b}");
        assert!(b.contains("is wrong, and why names the decision, unless what the user asked"), "{b}");
    }

    /// A turn that wrote more than the first step after the user's message (plots in its tool
    /// results) is read back further, up to the last step.
    #[test]
    fn a_long_turn_is_read_back_to_the_request() {
        let dir = crate::testdir::Gone::empty(std::env::temp_dir().join(format!("corral-turn-steps-{}", std::process::id())));
        let path = dir.0.join("t.jsonl");
        let result = format!(r#"{{"type":"user","message":{{"role":"user","content":[{{"type":"tool_result","content":"{}"}}]}}}}"#, "x".repeat(300));
        let lines = [r#"{"type":"user","message":{"role":"user","content":"Plot the waiting times"}}"#.to_string(), result.clone(), result.clone(), result];
        std::fs::write(&path, lines.join("\n") + "\n").unwrap();
        assert_eq!(last_user_message(&tail(&path, 400)), None, "the first step has only the plots");
        let text = transcript_turn_in(&path, &[400, 800, 2000]);
        assert_eq!(last_user_message(&text).as_deref(), Some("Plot the waiting times"));
        let short = transcript_turn_in(&path, &[400, 600]);
        assert_eq!(last_user_message(&short), None, "never past the last step");
    }

    /// The brief gives the request, each block numbered with what Corral found and recorded,
    /// and keeps warnings' text out when the user's rules keep values from agents.
    #[test]
    fn the_brief_has_the_code_the_blocks_load() {
        let dir = crate::testdir::Gone::empty(std::env::temp_dir().join(format!("corral-loaded-{}", std::process::id())));
        let root = dir.0.join("project");
        for (path, text) in [("functions/a.R", "f <- function(d) subset(d, age >= 18)\n"), ("sql/b.sql", "SELECT * FROM t WHERE dias <= {dias}\n"),
                             ("utils/clean.py", "def tidy(d):\n    return d.dropna()\n"), ("config/credentials.R", "pwd <- 1\n"),
                             ("big.R", &"x <- 1\n".repeat(MAX_LOADED_BYTES / 7 + 1))] {
            std::fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
            std::fs::write(root.join(path), text).unwrap();
        }
        std::fs::write(dir.0.join("elsewhere.R"), "y <- 2\n").unwrap();
        std::fs::write(dir.0.join("secrets.R"), "z <- 3\n").unwrap();
        let block = |time: &str, lang: &str, code: &str| crate::json::parse(&entry(time, "p", lang, code, "")).unwrap();
        let r = block("2000-01-01 10:00:00", "r", &format!("source(\"big.R\")\nsource(\"functions/a.R\")\nsource(\"{}\")\nsource(\"missing.R\")\n\
q <- read_query(\"sql/b.sql\", dias = 7)\nsource(\"config/credentials.R\")\nsource(\"{}\")\n", dir.0.join("elsewhere.R").display(), dir.0.join("secrets.R").display()));
        let py = block("2999-01-01 10:01:00", "python", "from utils.clean import tidy\nimport pandas as pd\nsource = 'functions/a.R'\n");
        let blocks = [r, py];
        let shown = shown_blocks(&blocks);
        let loaded = loaded_files(&shown, &root);
        // Each once, block by block: in each, the scripts it runs, then the files it names. A
        // script outside the project by its full path, as an agent's scratch folder keeps
        // one; outside it, one whose name says it holds credentials isn't read.
        let elsewhere = crate::audit::project_of(&std::fs::canonicalize(dir.0.join("elsewhere.R")).unwrap());
        assert_eq!(loaded.iter().map(|l| (l.name.as_str(), l.block)).collect::<Vec<_>>(),
                   [("big.R", 1), ("functions/a.R", 1), (elsewhere.as_str(), 1), ("config/credentials.R", 1), ("sql/b.sql", 1), ("utils/clean.py", 2)]);
        // A file written after its block ran says so; one before it doesn't.
        assert!(loaded[1].changed && !loaded[5].changed);
        let b = brief(Some("adults"), &blocks, &[], Some(&root), false, &Earlier::default(), &loaded);
        assert!(b.contains("# Code the blocks load") && b.contains("## functions/a.R (loaded in block 1; changed after it ran)\n\n```r\n   1 | f <- function(d)"), "{b}");
        assert!(b.contains("## sql/b.sql (loaded in block 1; changed after it ran)\n\n```sql\n") && b.contains("## utils/clean.py (loaded in block 2)\n\n```python\n"), "{b}");
        assert!(b.contains("Past what the brief holds, not shown: big.R (block 1).") && b.contains("hold credentials: config/credentials.R."), "{b}");
        assert!(b.contains(&format!("## {elsewhere} (loaded in block 1")) && b.contains("1 | y <- 2"), "{b}");
        assert!(!b.contains("pwd <- 1") && !b.contains("z <- 3"), "{b}");
        // A script named from home (~/) is found there.
        std::fs::write(dir.0.join("from-home.R"), "w <- 4\n").unwrap();
        let home = env::home();
        let ups = "../".repeat(home.components().count().saturating_sub(1));
        let real = std::fs::canonicalize(dir.0.join("from-home.R")).unwrap();
        let tilde = format!("~/{ups}{}", real.display().to_string().trim_start_matches('/'));
        let homed = [block("2000-01-01 10:02:00", "r", &format!("source(\"{tilde}\")\n"))];
        let loaded = loaded_files(&shown_blocks(&homed), &root);
        assert!(loaded.len() == 1 && loaded[0].code.as_deref().is_some_and(|c| c.contains("w <- 4")), "{tilde}");
        // A long file of helpers goes without the functions the blocks don't use, told by
        // name, the rest with its own line numbers; and fits where the whole file wouldn't.
        let unused: String = (0..900).map(|i| format!("old_{i} <- function(d) {{\n  a <- {i}\n  b <- a + 1\n  c <- b + 1\n  c\n}}\n")).collect();
        assert!(unused.len() > MAX_LOADED_BYTES - 10_000);
        std::fs::write(root.join("helpers.R"), format!("{unused}adults <- function(d) {{\n  key <- 1\n  subset(d, age >= AGE)\n}}\nAGE <- 18\n")).unwrap();
        let helped = [block("2000-01-01 10:03:00", "r", "source(\"helpers.R\")\na <- adults(d)\n")];
        let loaded = loaded_files(&shown_blocks(&helped), &root);
        let b = brief(Some("adults"), &helped, &[], Some(&root), false, &Earlier::default(), &loaded);
        assert!(b.contains("     … lines 1-5400 not shown, not used here: old_0(), old_1(), ") && b.contains("5403 |   subset(d, age >= AGE)") && b.contains("5405 | AGE <- 18"), "{b}");
        assert!(!b.contains("a <- 1\n"), "{b}");
        // No file loaded: the brief is as it was.
        assert!(!brief(Some("adults"), &blocks, &[], Some(&root), false, &Earlier::default(), &[]).contains("# Code the blocks load"));
    }

    /// A job's script is reviewed as a block: its code is the copy kept as it ran, not the
    /// command, which the brief names; one whose name says it holds credentials stays out.
    #[test]
    fn a_job_is_reviewed_by_its_script() {
        let job = |script: &str, more: &str| crate::json::parse(&entry("2026-12-10 10:05:00", "p", "r", &format!("corral run {script} 2026"),
            &format!(r#","job":true,"request":"1-a","scripts":[{{"path":"{script}","sha256":"00"}}]{more}"#))).unwrap();
        let read = |_: &Value| Some(b"d <- na.omit(d)\npassword <- 'x9'\nwrite.csv(d, 'out.csv')\n".to_vec());
        let e = with_script(&job("scripts/clean.R", ""), read);
        assert!(needs_review(std::slice::from_ref(&e), None));
        let looks = with_script(&job("scripts/look.R", ""), |_| Some(b"head(d)\n".to_vec()));
        assert!(!needs_review(&[looks], None), "one that only looks needs none");
        let b = brief(None, std::slice::from_ref(&e), &[], None, false, &Earlier::default(), &[]);
        assert!(b.contains("## Block 1 (R, 10:05:00, a job)") && b.contains("`corral run scripts/clean.R 2026` ran this script") && b.contains("1 | d <- na.omit(d)"), "{b}");
        assert!(b.contains("none of the session's objects") && !b.contains("x9") && !b.contains("corral eval stopped"), "{b}");
        let b = |more: &str| brief(None, &[with_script(&job("a.R", more), read)], &[], None, false, &Earlier::default(), &[]);
        assert!(b(r#","status":"stopped""#).contains("stopped before its end") && b(r#","status":"running""#).contains("no record of what it did"));
        assert!(b(r#","status":"ok","waiter":"gone""#).contains("Nobody waited for its end"));
        let e = with_script(&job("config/credentials.R", ""), |_| panic!("read"));
        assert!(e.get("code").str().unwrap().contains("holds credentials"));
        assert!(with_script(&job("gone.R", ""), |_| None).get("code").str().unwrap().contains("no copy"));
        // Code given to it is in the log already, and a console's request stays as it is.
        let plain = crate::json::parse(&entry("2026-12-10 10:05:00", "p", "r", "x <- 1", "")).unwrap();
        assert_eq!(with_script(&plain, |_| panic!("read")).to_json(), plain.to_json());
        // One still running waits for a later turn; its end is found in the log.
        let running = job("a.R", r#","status":"running""#);
        let end = r#"{"decision":"ended","lang":"r","request":"1-a","job":true,"status":"error","time":"2026-12-10 10:09:00"}"#;
        assert!(run_ended(&running, end) && with_end(running, end).get("status").str() == Some("error"));
        assert_eq!(in_background(&crate::json::parse(r#"{"background_tasks":[{"id":"1","type":"shell","command":"corral run a.R"}]}"#).unwrap(), None), ["1"]);
    }

    #[test]
    fn the_brief_is_the_request_and_the_record() {
        let root = Path::new("/nonexistent-project");
        let e = crate::json::parse(&entry("2026-12-10 10:05:00", "p", "r", "d <- na.omit(d)\nmean(d$x)",
            r#","changes":[{"name":"d","before":[100,3],"after":[90,3]}],"warnings":["NAs introduced by coercion"]"#)).unwrap();
        let b = brief(Some("Mean income of adults"), std::slice::from_ref(&e), &[], Some(root), false, &Earlier::default(), &[]);
        assert!(b.contains("Mean income of adults") && b.contains("## Block 1 (R, 10:05:00)") && b.contains("1 | d <- na.omit(d)"), "{b}");
        assert!(b.contains("na.omit") && b.contains("100 → 90"), "{b}");
        assert!(b.contains("NAs introduced by coercion"), "{b}");
        let restricted = brief(None, std::slice::from_ref(&e), &[], Some(root), true, &Earlier::default(), &[]);
        assert!(!restricted.contains("NAs introduced") && restricted.contains("Corral doesn't have the user's words"), "{restricted}");
        // A long block early in the turn leaves out its own code, not the later blocks'.
        let long = crate::json::parse(&entry("2026-12-10 10:00:00", "p", "r", &"x <- 1\n".repeat(MAX_CODE_BYTES / 7 + 1), "")).unwrap();
        let later = crate::json::parse(&entry("2026-12-10 10:06:00", "p", "r", "adults <- subset(d, age > 18)", "")).unwrap();
        let blocks = [long, later.clone(), later];
        let b = brief(None, &blocks, &[], Some(root), false, &Earlier::default(), &[]);
        assert!(b.matches("subset(d, age > 18)").count() == 2 && b.matches("past what the brief holds").count() == 1, "{b}");
        assert_eq!(unseen(&blocks), 1);
        // Past the lines a brief shows of one block, it counts too.
        let many = crate::json::parse(&entry("2026-12-10 10:08:00", "p", "r", &"x\n".repeat(2001), "")).unwrap();
        assert_eq!(unseen(std::slice::from_ref(&many)), 1);
        assert_eq!(unseen(&[crate::json::parse(&entry("2026-12-10 10:08:00", "p", "r", &"x\n".repeat(2000), "")).unwrap()]), 0);
        let timed_out = crate::json::parse(&entry("2026-12-10 10:07:00", "p", "r", "fit <- lm(y ~ x, d)", r#","status":"timeout""#)).unwrap();
        assert!(brief(None, &[timed_out], &[], Some(root), false, &Earlier::default(), &[]).contains("still running when corral eval stopped waiting"));
    }

    /// A concern goes back to the agent as a block, with each one and what to do; no
    /// concerns, or no review, is a line for the user.
    /// What the agent ran in its own shell is in the brief: each command, the scripts it ran
    /// as kept and the code given to it, numbered, secrets hidden; a turn whose shell code
    /// does more than look is reviewed for it, and one that only looks isn't.
    #[test]
    fn the_brief_has_what_the_agent_ran_in_its_own_shell() {
        let root = Path::new("/p");
        let line = |code: &str, extra: &str| crate::json::parse(&format!(r#"{{"decision":"outside","lang":"shell","runs":["Rscript"],"code":{}{extra}}}"#,
                                                                       Value::from(code).to_json())).unwrap();
        let entries = vec![
            line("Rscript scripts/fit.R && Rscript scripts/gone.R", r#","scripts":[{"path":"scripts/fit.R","sha256":"ab"},{"path":"scripts/gone.R","missing":true}]"#),
            line("python3 -c \"import json; print(json.load(open('out.json')).keys())\"", ""),
            line(&format!("Rscript scripts/load.R --password {}", "x".repeat(8)), r#","scripts":[{"path":"scripts/load.R","sha256":"cd","edited_after":true}]"#),
        ];
        let kept = |s: &Value| match s.get("sha256").str() {
            Some("ab") => Some(b"d <- read.csv('d.csv')\nadults <- subset(d, age > 18)\n".to_vec()),
            Some("cd") => Some(format!("password <- \"{}\"\nhead(d)\n", "y".repeat(8)).into_bytes()),
            _ => None,
        };
        let shells = shell_runs(&entries, root, kept);
        assert_eq!(shell_reasons(&shells), ["shell 1: a script that does more than look"], "code given to python3 and a script that only looks don't");
        let b = brief(Some("Share of adults?"), &[], &shells, Some(root), false, &Earlier::default(), &[]);
        assert!(b.contains("The agent ran no code in the user's live session (corral eval) this turn"), "{b}");
        assert!(b.contains("# What the agent ran in its own shell") && b.contains("## Shell 1\n\n```sh\nRscript scripts/fit.R && Rscript scripts/gone.R\n```"), "{b}");
        assert!(b.contains("### scripts/fit.R\n\n```r\n") && b.contains("2 | adults <- subset(d, age > 18)"), "{b}");
        assert!(b.contains("### scripts/gone.R\n\nNot shown: not there when the turn ended."), "{b}");
        assert!(b.contains("### code given to python3\n\n```python\n"), "{b}");
        assert!(b.contains("### scripts/load.R (the agent changed it after it ran: this may not be what ran)") && !b.contains(&"y".repeat(8)) && b.contains("Rscript scripts/load.R --password …"), "{b}");
        assert!(b.contains("\"shell 1, scripts/fit.R, lines 3-5\""), "{b}");
        // Past what the brief holds: named, not shown; a turn with no shell has no section.
        let big = |_: &Value| Some(vec![b'x'; MAX_SHELL_BYTES + 1]);
        let b = brief(None, &[], &shell_runs(&entries[..1], root, big), Some(root), false, &Earlier::default(), &[]);
        assert!(b.contains("### scripts/fit.R\n\nNot shown: past what the brief holds."), "{b}");
        assert!(!brief(None, &[], &[], Some(root), false, &Earlier::default(), &[]).contains("its own shell\n"));
        // Only commands that ran code count: not a read, a write, nor a shell line with no engine.
        let read = crate::json::parse(r#"{"decision":"outside","lang":"read","code":"d.csv"}"#).unwrap();
        let ls = crate::json::parse(r#"{"decision":"outside","lang":"shell","code":"rm d.csv"}"#).unwrap();
        assert!(ran_code(&entries[0]) && !ran_code(&read) && !ran_code(&ls));
    }

    /// A concern on what the agent ran in its own shell is fixed and checked where it ran.
    /// The turn is the console's project's, wherever the agent moved in its shell.
    #[test]
    fn a_turn_belongs_to_the_console_s_project() {
        let scratch = Path::new("/tmp/scratchpad");
        let console = obj(vec![("started_in", "/work/oncology".into()), ("cwd", "/work/oncology/sub".into())]);
        assert_eq!(turn_root(Some(&console), Some(scratch)), Some(PathBuf::from("/work/oncology")));
        let older = obj(vec![("started_in", "".into()), ("cwd", "/work/oncology".into())]);
        assert_eq!(turn_root(Some(&older), Some(scratch)), Some(PathBuf::from("/work/oncology")));
        assert_eq!(turn_root(None, Some(scratch)), Some(scratch.to_path_buf()));
        assert_eq!(turn_root(Some(&obj(vec![])), None), None);
        // Where its code runs: the console's folder now, else its meta.json's; none when
        // the console ended before the turn did, so no file is read for the blocks.
        assert_eq!(console_folder(Some(&console), |_| Some(PathBuf::from("/work/elsewhere"))), Some(PathBuf::from("/work/elsewhere")));
        assert_eq!(console_folder(Some(&console), |_| None), Some(PathBuf::from("/work/oncology/sub")));
        assert_eq!(console_folder(None, |_| Some(PathBuf::from("/work/elsewhere"))), None);
        let dir = crate::testdir::Gone::empty(std::env::temp_dir().join(format!("corral-here-{}", std::process::id())));
        std::fs::write(dir.0.join("tidy.R"), "d <- na.omit(d)\n").unwrap();
        let block = crate::json::parse(&entry("2026-12-10 10:00:00", "p", "r", "source(\"tidy.R\")", "")).unwrap();
        assert!(!named_decisions(&block, Some(&dir.0)).is_empty() && named_decisions(&block, None).is_empty());
    }

    #[test]
    fn a_concern_on_the_agent_s_own_shell_is_fixed_where_it_ran() {
        let r = crate::json::parse(r#"{"outcome":"concerns","problems":1,"doubts":0,"shell":1,"reviewer":{"tool":"claude","model":"m"},
            "decisions":[{"decision":"subset(age > 18)","lines":"shell 1, fit.R, line 2","verdict":"wrong","why":"it leaves out those aged 18"}]}"#).unwrap();
        let said = answer_for_agent(&r).get("reason").str().unwrap_or("").to_string();
        assert!(said.contains(tr("with corral eval and in your own shell", "con corral eval y en tu propia terminal")), "{said}");
        assert!(said.contains(tr("fix a problem found there in the script and run it again", "corrige un problema encontrado ahí en el script y vuelve a correrlo")), "{said}");
        let mut plain = r.clone();
        plain.set("shell", 0.0.into());
        assert!(!answer_for_agent(&plain).get("reason").str().unwrap_or("").contains(tr("own shell", "propia terminal")));
    }

    #[test]
    fn the_agent_hears_the_concerns() {
        let r = crate::json::parse(r#"{"outcome":"concerns","problems":1,"doubts":1,"reviewer":{"tool":"claude","model":"opus"},
            "decisions":[{"decision":"age > 18","lines":"block 1, line 2","verdict":"wrong","why":"leaves out those aged 18"},
                         {"decision":"mean of rates","lines":"block 2, line 1","verdict":"doubtful","why":"regions weigh the same"},
                         {"decision":"lm","lines":"","verdict":"holds","why":"fine"}]}"#).unwrap();
        let a = answer_for_agent(&r);
        assert_eq!(a.get("decision").str(), Some("block"));
        let reason = a.get("reason").str().unwrap();
        assert!(reason.contains("(claude, opus)") && reason.contains("age > 18 (block 1, line 2): leaves out those aged 18") && reason.contains("mean of rates") && !reason.contains("lm"), "{reason}");
        let fine = answer_for_agent(&crate::json::parse(r#"{"outcome":"no concerns","reviewer":{"tool":"agy","model":"gemini-4-neon-high"}}"#).unwrap());
        assert!(fine.get("decision").is_null() && fine.get("systemMessage").str().is_some_and(|m| m.contains("agy, gemini-4-neon-high") && !m.contains("block(s)")));
        // The user hears when the reviewer didn't get some blocks' code.
        let partly = answer_for_agent(&crate::json::parse(r#"{"outcome":"no concerns","unseen":2,"reviewer":{"tool":"claude"}}"#).unwrap());
        assert!(partly.get("systemMessage").str().is_some_and(|m| m.contains(tr("code of 2 block(s)", "código de 2 bloque(s)"))), "{}", partly.to_json());
        // A concern raised before and still open is marked, and the agent asks the user to
        // decide it rather than explain it again.
        let again = answer_for_agent(&crate::json::parse(r#"{"outcome":"concerns","problems":1,"doubts":0,"repeats":1,"reviewer":{"tool":"claude"},
            "decisions":[{"decision":"fn = 0 for M. Norte","lines":"block 1, line 3","verdict":"wrong","why":"keeps its vp","raised_before":true}]}"#).unwrap());
        let reason = again.get("reason").str().unwrap();
        assert!(reason.contains(tr("✗ wrong, raised before: fn = 0 for M. Norte", "✗ equivocado, planteado antes: fn = 0 for M. Norte")), "{reason}");
        assert!(reason.contains(tr("ask the user to decide it", "pídele al usuario que lo decida")), "{reason}");
        assert!(reason.contains(tr("run corral decide", "ejecuta corral decide")), "{reason}");
        assert!(again.get("systemMessage").str().unwrap().contains(tr("(1 raised before)", "(1 planteados antes)")));
        let failed = answer_for_agent(&crate::json::parse(r#"{"outcome":"couldn't review","why":"the reviewer didn't answer"}"#).unwrap());
        assert!(failed.get("decision").is_null() && failed.get("systemMessage").str().is_some_and(|m| m.contains("didn't answer")));
    }
}
