//! The review of an agent's turn: what an agent did in the user's session to answer a
//! chat request, reviewed before it answers, when it made a decision the results rest on.
//!
//! `corral review` covers scripts; most of the work an agent does for a request goes
//! through `corral eval` in the shared session and never becomes one. At the end of each
//! turn the agent's own hook runs `corral _turn-review AGENT` (Claude Code's and Codex's
//! Stop, Gemini CLI's AfterAgent, Corral's opencode plugin on session.idle). It reads,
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
//! warnings as the user's agent_output allows), never the agent's conversation or summary.
//! It can't run checks here: the blocks ran in a live session, not from scratch.
//!
//! A problem or a doubt goes back to the agent before it answers (the hook's block
//! decision, which every one of these agents reads as a new message): it fixes what the
//! record shows wrong, or says why it holds, and tells the user what the review found. A
//! review with no concerns, or one that couldn't run, is a line the agent's window shows
//! the user. The turn the agent then continues isn't reviewed again. Each review is kept
//! in state_dir/verify/turn-<id>.json and goes in the audit log.
//!
//! Off with `corral config turn_review off` (on by default), and never in a sensitive
//! project, which makes no connections. It reviews honest work: an agent that runs this
//! command itself, or works outside `corral eval`, isn't held by it.

use crate::env;
use crate::i18n::tr;
use crate::json::{obj, Value};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Instant;

/// How far back a turn reaches when Corral has no mark of when the one before it ended.
const FIRST_TURN_MINUTES: i64 = 30;
/// What of a turn goes in the brief: blocks, and bytes of code.
const MAX_BLOCKS: usize = 60;
const MAX_CODE_BYTES: usize = 150_000;
/// How much of the user's request, and how much of the audit log and of a transcript
/// Corral reads from their end.
const REQUEST_CHARS: usize = 4000;
const LOG_TAIL: u64 = 8 << 20;
const TRANSCRIPT_TAIL: u64 = 4 << 20;

/// Whether an agent's turn is reviewed at its end (`corral config turn_review`, on by default).
pub(crate) fn on() -> bool {
    env::config().get("turn_review").str() != Some("off")
}

fn usage() -> &'static str {
    tr("usage: corral _turn-review AGENT   (an agent's end-of-turn hook runs it; the hook's input on stdin)\n\
        \x20      corral _turn-review --entries FILE [--request TEXT] [--root FOLDER]   (blocks as the audit log keeps them; prints the review)",
       "uso: corral _turn-review AGENTE   (lo corre el hook de fin de turno de un agente; la entrada del hook por stdin)\n\
        \x20     corral _turn-review --entries ARCHIVO [--request TEXTO] [--root CARPETA]   (bloques como los guarda el registro; imprime la revisión)")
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
    // Never in the agent's way: whatever happens, the hook ends well, saying at most a line.
    if let Some(out) = hook(agent, &input) {
        println!("{}", out.to_json());
    }
    Ok(())
}

/// What the hook answers the agent, if anything: a block with the review for it, or a line
/// for the user.
fn hook(agent: &str, input: &Value) -> Option<Value> {
    // Corral's consoles are herdr panes, and the audit log names the agent's pane.
    let pane = std::env::var("HERDR_PANE_ID").ok().filter(|p| !p.is_empty())?;
    let root = input.get("cwd").str().map(PathBuf::from).or_else(|| std::env::current_dir().ok());
    let now = now_text();
    let mark = mark_file(&pane);
    let since = std::fs::read_to_string(&mark).ok().map(|t| t.trim().to_string()).filter(|t| t.len() == 19)
        .unwrap_or_else(|| minutes_before(&now, FIRST_TURN_MINUTES));
    // This turn ends now, reviewed or not: the next one starts here.
    if let Some(dir) = mark.parent() {
        let _ = std::fs::create_dir_all(dir);
        env::make_private(dir);
    }
    let _ = env::write_private(&mark, now.as_bytes());
    let log = log_tail();
    // What the agent did outside Corral this turn goes in the audit log, reviewed or not;
    // in a sensitive project the user hears it now.
    let outside = crate::outside::record_turn(agent, input, &pane, &log, root.as_deref());
    let said = if crate::profile::local_only(root.as_deref()) { crate::outside::line_for_user(&outside) } else { None };
    // The turn the agent continued after a review isn't reviewed again.
    if !on() || input.get("stop_hook_active") == &Value::Bool(true) {
        return said;
    }
    let blocks = turn_blocks(&log, &pane, &since);
    let Some(root) = root else { return said };
    if !needs_review(&blocks, &root) || crate::profile::local_only(Some(&root)) {
        return said;
    }
    let request = request_of(input);
    let r = review_turn(&blocks, &root, request.as_deref(), agent);
    Some(answer_for_agent(&r))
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

/// The blocks `pane`'s agent ran in a console after `since`: requests in R, Python or SQL
/// that ran (to their end, or to an error).
fn turn_blocks(log: &str, pane: &str, since: &str) -> Vec<Value> {
    let mut out: Vec<Value> = log.lines().rev()
        .filter_map(|l| crate::json::parse(l).ok())
        .take_while(|e| e.get("time").str().is_some_and(|t| t > since))
        .filter(|e| e.get("agent_pane").str() == Some(pane)
            && matches!(e.get("lang").str(), Some("r" | "python" | "sql"))
            && e.get("decision").str() == Some("ran")
            && !matches!(e.get("status").str(), Some("expired" | "timeout")))
        .collect();
    out.reverse();
    out
}

/// What in a block makes the turn worth a review, by Corral's own record: the decisions its
/// classifier names (dropping, inventing or sampling data; a model or a test), a table that
/// was there with other rows after it, or the project's files it wrote.
fn decisions_in(e: &Value, root: &Path) -> Vec<String> {
    let mut out = named_decisions(e, root);
    let rows = |c: &Value, k: &str| c.get(k).arr().first().and_then(Value::num);
    out.extend(e.get("changes").arr().iter()
        .filter(|c| matches!((rows(c, "before"), rows(c, "after")), (Some(b), Some(a)) if a != b))
        .filter_map(|c| c.get("name").str().map(|n| format!("rows of {n} changed"))));
    out.extend(e.get("files").arr().iter()
        .filter(|f| matches!(f.get("change").str(), Some("new" | "changed")))
        .filter_map(|f| f.get("path").str().map(|p| format!("wrote {p}"))));
    out
}

/// The decisions Corral's classifier names in a block's code: dropping, inventing or
/// sampling data, and models and tests.
fn named_decisions(e: &Value, root: &Path) -> Vec<String> {
    let lang = e.get("lang").str().unwrap_or("r");
    let code = e.get("code").str().unwrap_or("");
    let place = crate::risk::Place { folder: Some(root), since: None };
    crate::risk::with_scripts_read(|| crate::risk::chunk_reasons(lang, code, place)).0.into_iter()
        .filter(|r| matches!(r.kind, "bias" | "models"))
        .map(|r| r.text).collect()
}

/// Why a turn needs a review, block by block: one does more than look (a filter, a join, a
/// recode, a computed answer…), or its record shows a decision looking can hide (head()
/// kept in place of the table, a file written). None: it only explored.
fn review_reasons(blocks: &[Value], root: &Path) -> Vec<String> {
    blocks.iter().enumerate().flat_map(|(i, e)| {
        let mut why = decisions_in(e, root);
        if !crate::risk::only_looks(e.get("lang").str().unwrap_or("r"), e.get("code").str().unwrap_or("")) {
            why.push("more than looking".into());
        }
        why.into_iter().map(move |w| format!("block {}: {w}", i + 1))
    }).collect()
}

fn needs_review(blocks: &[Value], root: &Path) -> bool {
    !review_reasons(blocks, root).is_empty()
}

/// The user's request this turn answers, in their words: given by the hook (Gemini CLI's
/// prompt, opencode's plugin), else the last message of theirs in the agent's transcript.
fn request_of(input: &Value) -> Option<String> {
    let given = input.get("prompt").str().map(String::from)
        .or_else(|| input.get("transcript_path").str().and_then(|p| last_user_message(&tail(Path::new(p), TRANSCRIPT_TAIL))));
    given.map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).map(|t| {
        if t.chars().count() > REQUEST_CHARS { t.chars().take(REQUEST_CHARS).collect::<String>() + " […]" } else { t }
    })
}

/// The last message the user typed in a transcript.
fn last_user_message(text: &str) -> Option<String> {
    text.lines().rev().filter_map(|l| crate::json::parse(l).ok()).find_map(|e| user_words(&e))
}

/// What the user typed, when a transcript entry is a message of theirs, as Claude Code
/// (type user, its text), Codex (a user message's input_text) or Gemini CLI (type user,
/// its parts' text) keep it. What an agent adds as if the user said it (tool results,
/// context in tags, Corral's own review) isn't theirs.
pub(crate) fn user_words(e: &Value) -> Option<String> {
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
    (!t.is_empty() && !t.starts_with('<') && !t.starts_with("[corral]") && !t.starts_with("# AGENTS.md")).then(|| t.to_string())
}

/// The reviewer's role for a turn, the same every time.
const SYSTEM: &str = "You review the decisions an agent made in a data analysis, in the code it ran in the user's live \
session to answer the user's request, before it tells the user what it found. You did not write it and you never saw \
the agent's conversation: you have only the user's request and what Corral recorded about each block of code. You \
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
pub(crate) fn brief(request: Option<&str>, blocks: &[Value], root: &Path, restricted: bool) -> String {
    let mut b = String::from("# What the user asked\n\n");
    match request {
        Some(r) => b += &format!("{r}\n"),
        None => b += "Corral doesn't have the user's words for this turn: judge by the code.\n",
    }
    let shown: Vec<&Value> = blocks.iter().rev().take(MAX_BLOCKS).collect::<Vec<_>>().into_iter().rev().collect();
    b += &format!("\n# What the agent ran\n\nThe agent ran these {} block(s) of code in the user's live session (corral eval), in this order. \
Each block's lines are numbered.\n", shown.len());
    if blocks.len() > shown.len() {
        b += &format!("It ran {} earlier block(s) in this turn that aren't shown.\n", blocks.len() - shown.len());
    }
    let mut bytes = 0;
    for (i, e) in shown.iter().enumerate() {
        let lang = e.get("lang").str().unwrap_or("r");
        let language = match lang { "python" => "Python", "sql" => "SQL", _ => "R" };
        let code = e.get("code").str().unwrap_or("");
        let time = e.get("time").str().and_then(|t| t.get(11..)).unwrap_or("");
        b += &format!("\n## Block {} ({language}, {time})\n\n", i + 1);
        bytes += code.len();
        if bytes > MAX_CODE_BYTES {
            b += "Its code is past what the brief holds.\n";
            continue;
        }
        b += &format!("```{lang}\n{}```\n", crate::review::numbered(code));
        // What it did to the data and the files is below, as recorded.
        let found = named_decisions(e, root);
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
        if e.get("status").str() == Some("error") {
            b += "It ended in an error.\n";
        }
    }
    let reply = if crate::i18n::es() { "Spanish" } else { "English" };
    b += &format!("\n# What to do\n\nFor each decision the agent's results rest on (a filter, a recode, a join, a denominator, a threshold, \
imputation, a sample, a model or a test), give:\n\
- decision: what it is, in a few words\n\
- lines: where, as \"block 2, lines 3-5\"\n\
- verdict: holds, doubtful, wrong or cannot_tell\n\
- why: one to three sentences, in {reply}, naming the evidence\n\
Leave check empty: Corral can't run checks on a turn.\n\
Then summary: one sentence, in {reply}, on whether what the agent found can be told to the user as it is.\n");
    b
}

/// The review of a turn's blocks, recorded and audited.
fn review_turn(blocks: &[Value], root: &Path, request: Option<&str>, agent: &str) -> Value {
    let dir = crate::verify::verify_dir();
    let _ = std::fs::create_dir_all(&dir);
    env::make_private(&dir);
    let id = crate::verify::sortable_id();
    let file = dir.join(format!("turn-{id}.json"));
    let rules = crate::profile::folder_rules(root);
    let restricted = rules.sensitive || rules.output != "full";
    let started = Instant::now();
    let brief = brief(request, blocks, root, restricted);
    let reviewer = crate::review::Reviewer::chosen();
    let mut record = obj(vec![
        ("turn_review", 1.0.into()),
        ("id", id.as_str().into()),
        ("time", now_text().into()),
        ("root", root.display().to_string().into()),
        ("agent", agent.into()),
        ("agent_pane", std::env::var("HERDR_PANE_ID").ok().map(Value::from).unwrap_or(Value::Null)),
        ("blocks", Value::Arr(blocks.iter().map(|e| e.get("time").clone()).collect())),
        ("reviewed_for", Value::Arr(review_reasons(blocks, root).into_iter().map(Value::from).collect())),
        ("restricted", restricted.into()),
        ("review_file", file.display().to_string().into()),
        ("brief", brief.as_str().into()),
    ]);
    let ask_dir = dir.join(format!("turn-{id}-ask"));
    let mut kept: Vec<String> = Vec::new();
    let answer = crate::review::ask(&reviewer, SYSTEM, &brief, &ask_dir, &mut kept);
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
            record.set("decisions", Value::Arr(a.decisions.iter().map(|d| obj(vec![
                ("decision", d.decision.as_str().into()), ("lines", d.lines.as_str().into()),
                ("verdict", d.verdict.as_str().into()), ("why", d.why.as_str().into()),
            ])).collect()));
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
    crate::audit::record(obj(vec![
        ("decision", "reviewed".into()),
        ("lang", "turn".into()),
        ("agent_pane", record.get("agent_pane").clone()),
        ("workspace", env::current_workspace().map(Value::from).unwrap_or(Value::Null)),
        ("file", root.display().to_string().into()),
        ("outcome", record.get("outcome").clone()),
        ("concerns", record.get("concerns").clone()),
        ("review", file.display().to_string().into()),
        ("reviewer", record.get("reviewer").get("tool").clone()),
        ("model", record.get("reviewer").get("model").clone()),
        ("cost_usd", record.get("cost_usd").clone()),
        ("tokens", record.get("tokens").clone()),
        ("blocks", (blocks.len() as f64).into()),
        ("asked_by", "end of turn".into()),
    ]));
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
        Some(format!("  {word}: {}{lines}: {}", d.get("decision").str().unwrap_or(""), d.get("why").str().unwrap_or("")))
    }).collect()
}

/// The hook's answer: a block that gives the agent the review when it has concerns, else a
/// line for the user (every one of these agents shows a systemMessage).
pub(crate) fn answer_for_agent(r: &Value) -> Value {
    let problems = r.get("problems").num().unwrap_or(0.0) as usize;
    let doubts = r.get("doubts").num().unwrap_or(0.0) as usize;
    let who = who(r);
    match r.get("outcome").str() {
        Some("concerns") => {
            let found = crate::review::found(problems, doubts);
            let mut reason = trf!("[corral] Corral reviewed this turn before you answer: a second agent ({who}), with clean context, read the code you ran with corral eval and what Corral recorded of it. It found {found}:",
                                  "[corral] Corral revisó este turno antes de que respondas: un segundo agente ({who}), con contexto limpio, leyó el código que corriste con corral eval y lo que Corral registró de él. Encontró {found}:");
            for l in concern_lines(r) {
                reason += &format!("\n{l}");
            }
            reason += "\n";
            reason += if problems > 0 {
                tr("Fix each problem in the user's session with corral eval, or, when the record misled the reviewer, say why the decision holds; settle each doubt you can with a short check there. Then tell the user, in a few lines, what the review found (each problem and each doubt) and what you did. Corral won't review this turn again.",
                   "Corrige cada problema en la sesión del usuario con corral eval, o, si el registro confundió al revisor, di por qué la decisión se sostiene; resuelve cada duda que puedas con una comprobación corta ahí. Luego cuéntale al usuario, en pocas líneas, lo que encontró la revisión (cada problema y cada duda) y lo que hiciste. Corral no revisará de nuevo este turno.")
            } else {
                tr("Settle each doubt you can with a short check in the user's session (corral eval), and change nothing unless a check shows a mistake. Then tell the user, in a few lines, each doubt and what the check showed, or what would settle it. Corral won't review this turn again.",
                   "Resuelve cada duda que puedas con una comprobación corta en la sesión del usuario (corral eval), y no cambies nada salvo que una comprobación muestre un error. Luego cuéntale al usuario, en pocas líneas, cada duda y lo que mostró la comprobación, o qué la resolvería. Corral no revisará de nuevo este turno.")
            };
            let shown = trf!("Corral reviewed this turn ({who}): {found}; the agent answers them.", "Corral revisó este turno ({who}): {found}; el agente los atiende.");
            env::toast(tr("Turn reviewed", "Turno revisado"), &shown);
            obj(vec![("decision", "block".into()), ("reason", reason.into()), ("systemMessage", shown.into())])
        }
        Some("no concerns") => obj(vec![("systemMessage", trf!("Corral reviewed this turn ({who}): no concerns.", "Corral revisó este turno ({who}): sin reparos.").into())]),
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
    let blocks: Vec<Value> = text.lines().filter_map(|l| crate::json::parse(l).ok()).collect();
    let root = opt("--root").map(PathBuf::from).or_else(|| std::env::current_dir().ok()).unwrap_or_default();
    if crate::profile::local_only(Some(&root)) {
        return Err(tr("this project is sensitive: Corral makes no connections for it", "este proyecto es sensible: Corral no hace conexiones para él").into());
    }
    let mut r = review_turn(&blocks, &root, opt("--request").as_deref(), "entries");
    r.set("needed", needs_review(&blocks, &root).into());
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
    /// Corral's own lines and requests that didn't run aren't in it.
    #[test]
    fn a_turn_is_what_the_pane_ran_since_the_last() {
        let log = [
            entry("2026-12-10 10:00:00", "w1:p1", "r", "old <- 1", ""),
            entry("2026-12-10 10:05:00", "w1:p1", "r", "d <- read.csv('d.csv')", ""),
            entry("2026-12-10 10:05:01", "w1:p2", "r", "other <- 1", ""),
            r#"{"time":"2026-12-10 10:05:02","decision":"reviewed","lang":"review","agent_pane":"w1:p1"}"#.to_string(),
            entry("2026-12-10 10:05:03", "w1:p1", "python", "x = 1", r#","status":"expired""#),
            entry("2026-12-10 10:05:04", "w1:p1", "sql", "select 1", ""),
        ].join("\n");
        let codes: Vec<String> = turn_blocks(&log, "w1:p1", "2026-12-10 10:00:00").iter().map(|e| e.get("code").str().unwrap_or("").to_string()).collect();
        assert_eq!(codes, ["d <- read.csv('d.csv')", "select 1"]);
        assert!(turn_blocks(&log, "w1:p1", "2026-12-10 10:05:04").is_empty());
    }

    /// A review only for a turn that did more than look: exploration costs nothing.
    #[test]
    fn only_a_decision_asks_for_a_review() {
        let root = Path::new("/nonexistent-project");
        let e = |code: &str, extra: &str| crate::json::parse(&entry("2026-12-10 10:00:00", "p", "r", code, extra)).unwrap();
        let py = |code: &str| crate::json::parse(&entry("2026-12-10 10:00:00", "p", "python", code, "")).unwrap();
        let explored = [e("d <- read.csv('d.csv')", r#","changes":[{"name":"d","before":null,"after":[100,3]}]"#),
                        e("names(d)\nhead(d)\nnrow(d)", ""), e("table(d$region)", ""), py("df.info()")];
        assert!(!needs_review(&explored, root));
        for code in ["d <- na.omit(d)", "fit <- lm(y ~ x, d)", "adults <- subset(d, age > 18)", "mean(d$income)", "d$z <- 1"] {
            assert!(needs_review(&[e(code, "")], root), "{code}");
        }
        assert!(needs_review(&[py("rate = cases / pop * 1e5")], root));
        let why = review_reasons(&[e("head(d)", ""), e("d <- na.omit(d)", "")], root);
        assert!(why.len() == 2 && why.iter().all(|w| w.starts_with("block 2: ")) && why[1] == "block 2: more than looking", "{why:?}");
        // Rows dropped by what looks like looking show in the shapes; files written, too.
        assert!(needs_review(&[e("d <- head(d, 100)", r#","changes":[{"name":"d","before":[1000,3],"after":[100,3]}]"#)], root));
        assert!(needs_review(&[e("print(d)", r#","files":[{"path":"out/t.csv","change":"new","size":10}]"#)], root));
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
        let gemini = crate::json::parse(r#"{"prompt":"  Compare the two years  ","transcript_path":"/nonexistent"}"#).unwrap();
        assert_eq!(request_of(&gemini).as_deref(), Some("Compare the two years"));
    }

    /// The brief gives the request, each block numbered with what Corral found and recorded,
    /// and keeps warnings' text out when the user's rules keep values from agents.
    #[test]
    fn the_brief_is_the_request_and_the_record() {
        let root = Path::new("/nonexistent-project");
        let e = crate::json::parse(&entry("2026-12-10 10:05:00", "p", "r", "d <- na.omit(d)\nmean(d$x)",
            r#","changes":[{"name":"d","before":[100,3],"after":[90,3]}],"warnings":["NAs introduced by coercion"]"#)).unwrap();
        let b = brief(Some("Mean income of adults"), std::slice::from_ref(&e), root, false);
        assert!(b.contains("Mean income of adults") && b.contains("## Block 1 (R, 10:05:00)") && b.contains("1 | d <- na.omit(d)"), "{b}");
        assert!(b.contains("na.omit") && b.contains("100 → 90"), "{b}");
        assert!(b.contains("NAs introduced by coercion"), "{b}");
        let restricted = brief(None, std::slice::from_ref(&e), root, true);
        assert!(!restricted.contains("NAs introduced") && restricted.contains("Corral doesn't have the user's words"), "{restricted}");
    }

    /// A concern goes back to the agent as a block, with each one and what to do; no
    /// concerns, or no review, is a line for the user.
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
        assert!(fine.get("decision").is_null() && fine.get("systemMessage").str().is_some_and(|m| m.contains("agy, gemini-4-neon-high")));
        let failed = answer_for_agent(&crate::json::parse(r#"{"outcome":"couldn't review","why":"the reviewer didn't answer"}"#).unwrap());
        assert!(failed.get("decision").is_null() && failed.get("systemMessage").str().is_some_and(|m| m.contains("didn't answer")));
    }
}
