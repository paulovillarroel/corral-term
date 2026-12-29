//! What an agent did outside Corral in a turn: the shell commands of its own that ran R,
//! Python, DuckDB or a SQL client (psql, sqlite3, bq…), the data files it opened itself
//! (cat, head… in its shell, or its own read tool), and those it wrote or deleted itself
//! (its write and edit tools, or rm, mv, cp, tee, `sed -i` and `>` in its shell). Corral's
//! consoles record what goes through `corral eval`; this is the rest, which the audit log
//! otherwise never sees: analysis no one can trace, and, in a sensitive project, values
//! that reached the model without Corral's output rules.
//!
//! A script file the agent ran (`Rscript clean.R`, `python fit.py`, `psql -f q.sql`) is
//! kept as it was at the end of the turn, once for each SHA-256, in
//! ~/.local/state/corral/scripts/: the command alone doesn't say what ran, and the agent's
//! scripts are often edited again or deleted. The line names it by its SHA-256, and says
//! when the agent changed it after it ran, in the calls Corral read.
//!
//! It is read at the end of each turn, by the hook that reviews it (crate::turn), from the
//! agent's own record of its tool calls: Claude Code's and Codex's transcripts, Gemini
//! CLI's chat, and for opencode what Corral's plugin saw it call. Each call goes in the
//! audit log once, as an "outside" entry. It records and never blocks: the agent ran
//! these before Corral could see them.
//!
//! Corral notes how far it has read each record (outside-read.json), and each turn reads
//! what came after: the turn that just ended and any the user interrupted before it (no
//! hook runs for those). Claude Code keeps each subagent's calls in a transcript of its
//! own, next to the session's; those that changed since are read too.
//!
//! It finds the common forms: a command through env, timeout or nice, by its full path,
//! in a pipeline, or inside `sh -c`, and a data file by its extension. A script's folder
//! follows the command's `cd` and the variables it set (`S=/tmp/x; Rscript $S/a.R`). A
//! command built from a variable, a file read or written by a script of the agent's own,
//! and the subagents of Codex and Gemini CLI escape it.

use crate::env;
use crate::i18n::tr;
use crate::json::{obj, Value};
use std::collections::HashSet;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// How much of a record is read at most, from its end: as much as a turn's review reads
/// (crate::turn), whose steps a first read also takes.
const MOST_READ: u64 = crate::turn::TRANSCRIPT_STEPS[crate::turn::TRANSCRIPT_STEPS.len() - 1];
/// How far back a subagent's transcript, not read yet, counts as this turn's when Corral
/// has no mark of when it last read the session (as crate::turn's first turn).
const FIRST_READ_SECONDS: u64 = 30 * 60;
/// How long Corral keeps its place in a record it hasn't read since.
const CURSOR_DAYS: u64 = 30;
/// How deep `sh -c '…'` inside `sh -c '…'` is followed.
const SHELL_DEPTH: usize = 3;
/// Programs that run analysis: R's, Python's and DuckDB's.
const INTERPRETERS: &[&str] = &["Rscript", "R", "radian", "ipython", "ipython3", "jupyter", "duckdb"];
/// SQL clients: what they run reaches a database, and comes back to the agent.
const SQL_CLIENTS: &[&str] = &["psql", "sqlite3", "mysql", "mariadb", "bq", "sqlcmd", "snowsql", "clickhouse-client"];
/// A script file larger than this is named by its SHA-256 without a copy kept.
const KEPT_MOST: u64 = 1 << 20;
/// Programs that run another in a project's environment (`uv run python …`).
const RUNNERS: &[&str] = &["uv", "poetry", "pixi", "pdm", "hatch", "conda", "mamba", "micromamba", "rye", "pipenv"];
/// Their options that take a value, as a separate word.
const RUNNER_VALUES: &[&str] = &["--with", "--with-requirements", "--with-editable", "--python", "-p", "--project", "--directory",
    "--env-file", "--extra", "--group", "--package", "--index", "--index-url", "-n", "--name", "--prefix", "--cwd", "-e",
    "--environment", "--manifest-path"];
/// Programs that show what a file holds.
const READERS: &[&str] = &["cat", "head", "tail", "less", "more", "bat", "batcat", "tac", "nl", "awk", "gawk", "mawk", "sed",
    "cut", "paste", "join", "grep", "egrep", "fgrep", "rg", "ag", "column", "sort", "uniq", "csvlook", "csvcut", "csvstat",
    "csvgrep", "xsv", "qsv", "mlr", "od", "xxd", "hexdump", "strings", "zcat", "gzcat", "zless", "zmore", "bzcat", "xzcat",
    "zstdcat", "jq", "vd", "visidata"];
/// What a data file ends in (after .gz, .bz2, .xz, .zst or .zip).
const DATA_EXTENSIONS: &[&str] = &["csv", "tsv", "tab", "psv", "dat", "fwf", "parquet", "pq", "feather", "arrow", "ipc",
    "xlsx", "xls", "xlsm", "xlsb", "ods", "sav", "zsav", "por", "dta", "sas7bdat", "xpt", "rds", "rda", "rdata", "sqlite",
    "sqlite3", "db", "duckdb", "dbf", "ndjson"];

/// A tool call of the agent's: a shell command, what its own read or search tool opened, or
/// what its write or edit tool wrote or deleted; the folder it ran in, when its record says;
/// whether it came in a turn before the one that just ended (one the user interrupted),
/// and the subagent that made it.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Call {
    pub id: String,
    pub shell: Option<String>,
    pub paths: Vec<String>,
    pub writes: Vec<String>,
    pub removes: Vec<String>,
    pub cwd: Option<String>,
    pub earlier: bool,
    pub subagent: Option<String>,
}

/// What a call did outside Corral: the programs it ran analysis with, the data files it
/// opened, wrote and deleted (as the call names them), and the script files it ran. Also
/// every file it wrote, of any kind, to tell a script changed after it ran. Scripts and
/// those files are where the call ran (its `cd` and variables followed): whole paths when
/// its folder is known.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Found {
    pub runs: Vec<String>,
    pub reads: Vec<String>,
    pub writes: Vec<String>,
    pub removes: Vec<String>,
    pub scripts: Vec<String>,
    pub script_with: Vec<String>,
    pub rewritten: Vec<String>,
    pub touched: Vec<String>,
}

impl Found {
    fn is_empty(&self) -> bool {
        self.runs.is_empty() && self.reads.is_empty() && self.writes.is_empty() && self.removes.is_empty()
    }
}

/// Corral's place in a record once a turn's calls are read: where it goes when every entry
/// went in, and, for a record read for the first time, where it goes when one didn't (the
/// start of what was read, so that the next turn reads it again). A record read before
/// keeps its place then.
pub(crate) struct Moved {
    key: String,
    done: Value,
    retry: Option<Value>,
}

/// The calls since Corral last read the agent's record: from opencode's plugin (which keeps
/// the calls it hasn't passed, its subagents' included), or from the agent's transcript and
/// its subagents'. `cursors` is where Corral left off in each (outside-read.json); also
/// returns where it leaves off now.
pub(crate) fn turn_calls(input: &Value, cursors: &Value) -> (Vec<Call>, Vec<Moved>) {
    if let Value::Arr(calls) = input.get("tool_calls") {
        return (calls.iter().filter_map(plugin_call).collect(), Vec::new());
    }
    let Some(path) = input.get("transcript_path").str().map(Path::new) else { return (Vec::new(), Vec::new()) };
    let now = unix_now();
    let key = |p: &Path| p.to_string_lossy().into_owned();
    let place = |at: u64, read: u64| obj(vec![("at", (at as f64).into()), ("read", (read as f64).into())]);
    let mine = cursors.get(&key(path));
    let at = mine.get("at").num().map(|n| n as u64);
    let (mut calls, start, end) = transcript_calls(path, at);
    // Claude Code's subagents: <session>.jsonl's calls, and <session>/subagents/agent-<id>.jsonl's.
    // One not read yet is read whole if it changed since Corral last read the session.
    let since = mine.get("read").num().map(|n| n as u64).unwrap_or(now.saturating_sub(FIRST_READ_SECONDS));
    let (subagents, looked) = subagent_files(&path.with_extension("").join("subagents"));
    // The session counts as read now only if its subagents could be looked at: if not, the
    // next turn looks for them from the same time.
    let mut moved = vec![Moved { key: key(path), done: place(end, if looked { now } else { since }),
                                 retry: at.is_none().then(|| place(start, since)) }];
    for (changed, sub) in subagents {
        let at = cursors.get(&key(&sub)).get("at").num().map(|n| n as u64);
        if at.is_none() && changed < since {
            continue;
        }
        let id = sub.file_stem().and_then(|n| n.to_str()).and_then(|n| n.strip_prefix("agent-")).unwrap_or("").to_string();
        let (text, end) = lines_from(&sub, at.unwrap_or(0), MOST_READ);
        calls.extend(text.lines().filter_map(|l| crate::json::parse(l).ok()).flat_map(|e| calls_in(&e))
            .map(|c| Call { subagent: Some(id.clone()), ..c }));
        moved.push(Moved { key: key(&sub), done: place(end, now), retry: at.is_none().then(|| place(0, now)) });
    }
    (calls, moved)
}

/// The transcripts of a session's subagents, with when each last changed, oldest first, and
/// whether the folder could be looked at (a session without one could).
fn subagent_files(dir: &Path) -> (Vec<(u64, PathBuf)>, bool) {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) => return (Vec::new(), e.kind() == std::io::ErrorKind::NotFound),
    };
    let (mut files, mut looked) = (Vec::new(), true);
    for entry in entries {
        let Ok(entry) = entry else {
            looked = false;
            continue;
        };
        let path = entry.path();
        if !path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("agent-") && n.ends_with(".jsonl")) {
            continue;
        }
        match modified(&path) {
            Some(t) => files.push((t, path)),
            None => looked = false,
        }
    }
    files.sort();
    (files, looked)
}

/// The calls in an agent's transcript since `at` (bytes into a JSONL transcript; messages
/// into one of Gemini CLI's older JSON chats), those before the user's last message marked
/// as an earlier turn's; with no `at`, or one past the end, the calls after that message.
/// Also returns where what it read starts (`at`, or that message) and where the next read
/// starts.
fn transcript_calls(path: &Path, at: Option<u64>) -> (Vec<Call>, u64, u64) {
    // Gemini CLI's chats before its JSONL ones: one JSON document, its messages in a list.
    if path.extension().is_some_and(|e| e == "json") {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        let doc = crate::json::parse(&text).unwrap_or(Value::Null);
        let messages = doc.get("messages").arr();
        let from = match at.map(|n| n as usize) {
            Some(n) if n <= messages.len() => return (since_cursor(messages[n..].to_vec()), n as u64, messages.len() as u64),
            _ => messages.iter().rposition(|e| crate::turn::user_words(e).is_some()).unwrap_or(0),
        };
        return (messages[from..].iter().flat_map(calls_in).collect(), from as u64, messages.len() as u64);
    }
    let len = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    match at {
        Some(at) if at <= len => {
            let (text, end) = lines_from(path, at, MOST_READ);
            (since_cursor(text.lines().filter_map(|l| crate::json::parse(l).ok()).collect()), at, end)
        }
        _ => first_read(path, &crate::turn::TRANSCRIPT_STEPS),
    }
}

/// The calls after the user's last message in a transcript Corral hasn't read: read from its
/// end in growing steps until it holds that message (a turn whose tool results carry plots
/// can write more than the first after it), up to the last step. Also returns where that
/// message starts, or the read when it isn't there, and where the next read starts.
fn first_read(path: &Path, steps: &[u64]) -> (Vec<Call>, u64, u64) {
    let mut read = (Vec::new(), 0, 0);
    for &most in steps {
        let (text, end) = lines_from(path, 0, most);
        let start = end - text.len() as u64;
        let (calls, from) = after_last_request(&text);
        read = (calls, start + from.unwrap_or(0) as u64, end);
        if from.is_some() || start == 0 {
            break;
        }
    }
    read
}

/// The complete lines of `path` from byte `from` (at most `most` bytes of them, the last),
/// and the byte after them: where the next read starts. A line still being written waits
/// for that read.
fn lines_from(path: &Path, from: u64, most: u64) -> (String, u64) {
    let Ok(mut f) = std::fs::File::open(path) else { return (String::new(), from) };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let start = from.max(len.saturating_sub(most));
    // Where the most it reads cuts the record, the byte before says whether a line starts there.
    let cut = start > from;
    let begin = if cut { start - 1 } else { start };
    if start >= len || f.seek(SeekFrom::Start(begin)).is_err() {
        return (String::new(), from.min(len));
    }
    let mut bytes = Vec::new();
    let _ = f.take(len - begin).read_to_end(&mut bytes);
    let Some(last) = bytes.iter().rposition(|b| *b == b'\n') else { return (String::new(), start) };
    // Cut inside a line: from the next one.
    let first = if !cut { 0 } else { bytes.iter().position(|b| *b == b'\n').map_or(last + 1, |i| i + 1) };
    let text = bytes.get(first..=last).map(|b| String::from_utf8_lossy(b).into_owned()).unwrap_or_default();
    (text, begin + last as u64 + 1)
}

/// The calls in a transcript's entries since Corral last read it: those before the user's
/// last message came in a turn that ended without the hook (the user interrupted it).
fn since_cursor(entries: Vec<Value>) -> Vec<Call> {
    let last = entries.iter().rposition(|e| crate::turn::user_words(e).is_some());
    entries.iter().enumerate()
        .flat_map(|(i, e)| calls_in(e).into_iter().map(move |c| Call { earlier: last.is_some_and(|l| i < l), ..c }))
        .collect()
}

/// Seconds since 1970, now and when a file last changed.
fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}
fn modified(path: &Path) -> Option<u64> {
    std::fs::metadata(path).ok()?.modified().ok()?.duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs())
}

/// Where Corral keeps its place in each agent's record: {path: {at, read}}.
fn cursor_file() -> PathBuf {
    env::state_dir().join("outside-read.json")
}

/// Keeps Corral's new place in the records it read (where it goes when `all_in`, every entry
/// went in, or else a first read's start), under a lock (two agents' turns can end together),
/// and lets go of those not read in CURSOR_DAYS.
fn save_cursors(moved: Vec<Moved>, all_in: bool) {
    let moved: Vec<(String, Value)> = moved.into_iter().filter_map(|m| Some((m.key, if all_in { m.done } else { m.retry? }))).collect();
    if moved.is_empty() {
        return;
    }
    let _lock = crate::audit::lock("outside-read.lock");
    let old = unix_now().saturating_sub(CURSOR_DAYS * 86_400) as f64;
    let mut all = match env::read_json(&cursor_file()) {
        Value::Obj(m) => m.into_iter().filter(|(_, v)| v.get("read").num().is_some_and(|t| t >= old)).collect::<Vec<_>>(),
        _ => Vec::new(),
    };
    for (path, place) in moved {
        match all.iter_mut().find(|(k, _)| *k == path) {
            Some((_, v)) => *v = place,
            None => all.push((path, place)),
        }
    }
    let _ = env::write_private(&cursor_file(), Value::Obj(all.into_iter().collect()).to_json().as_bytes());
}

/// The calls in a transcript's lines after the last message the user typed, and where in
/// `text` that message starts (None when there is none).
fn after_last_request(text: &str) -> (Vec<Call>, Option<usize>) {
    let (mut at, mut turn) = (text.len(), Vec::new());
    for line in text.split_inclusive('\n').rev() {
        at -= line.len();
        let Ok(e) = crate::json::parse(line.trim_end()) else { continue };
        if crate::turn::user_words(&e).is_some() {
            return (turn.iter().rev().flat_map(calls_in).collect(), Some(at));
        }
        turn.push(e);
    }
    (turn.iter().rev().flat_map(calls_in).collect(), None)
}

/// The tool calls in one transcript entry: Claude Code's tool_use, Codex's function and
/// shell calls, Gemini CLI's toolCalls.
fn calls_in(e: &Value) -> Vec<Call> {
    let mut out = Vec::new();
    let call = |id: &Value, shell: Option<String>, paths: Vec<String>| {
        id.str().map(|id| Call { id: id.to_string(), shell, paths, ..Call::default() })
    };
    let wrote = |id: &Value, writes: Vec<String>| id.str().map(|id| Call { id: id.to_string(), writes, ..Call::default() });
    let patched = |id: &Value, patch: &str| {
        let (writes, removes) = patch_files(patch);
        id.str().map(|id| Call { id: id.to_string(), writes, removes, ..Call::default() })
    };
    let strs = |vs: &[&Value]| vs.iter().filter_map(|v| v.str()).map(String::from).collect::<Vec<_>>();
    // A shell call's folder, as its tool was given it.
    let within = |c: Option<Call>, dir: &Value| c.map(|c| Call { cwd: dir.str().map(String::from), ..c });
    if e.get("type").str() == Some("assistant") {
        for c in e.get("message").get("content").arr().iter().filter(|c| c.get("type").str() == Some("tool_use")) {
            let i = c.get("input");
            out.extend(match c.get("name").str() {
                // Claude Code's shell keeps its folder from call to call: the entry's.
                Some("Bash") => within(call(c.get("id"), i.get("command").str().map(String::from), Vec::new()), e.get("cwd")),
                Some("Read") => call(c.get("id"), None, strs(&[i.get("file_path")])),
                Some("Grep") => call(c.get("id"), None, strs(&[i.get("path"), i.get("glob")])),
                Some("Write" | "Edit" | "MultiEdit") => wrote(c.get("id"), strs(&[i.get("file_path")])),
                Some("NotebookEdit") => wrote(c.get("id"), strs(&[i.get("notebook_path")])),
                _ => None,
            });
        }
    }
    if e.get("type").str() == Some("response_item") {
        let p = e.get("payload");
        let id = if p.get("call_id").is_null() { p.get("id") } else { p.get("call_id") };
        match p.get("type").str() {
            Some("function_call") => {
                let args = p.get("arguments").str().and_then(|a| crate::json::parse(a).ok()).unwrap_or(Value::Null);
                if p.get("name").str() == Some("apply_patch") {
                    out.extend(patched(id, args.get("input").str().or(p.get("arguments").str()).unwrap_or("")));
                }
                let command = match p.get("name").str() {
                    Some("exec_command") => args.get("cmd").str().map(String::from),
                    Some("shell_command") => args.get("command").str().map(String::from),
                    // Earlier versions': the command as the words it runs, ["bash", "-lc", "…"].
                    Some("shell" | "container.exec") => argv_command(args.get("command")),
                    _ => None,
                };
                out.extend(within(command.and_then(|c| call(id, Some(c), Vec::new())), args.get("workdir")));
            }
            // Its own edit tool: a patch that adds, changes, moves and deletes files.
            Some("custom_tool_call") if p.get("name").str() == Some("apply_patch") => out.extend(patched(id, p.get("input").str().unwrap_or(""))),
            Some("local_shell_call") => out.extend(within(argv_command(p.get("action").get("command")).and_then(|c| call(id, Some(c), Vec::new())),
                                                          p.get("action").get("working_directory"))),
            _ => {}
        }
    }
    for c in e.get("toolCalls").arr() {
        let a = c.get("args");
        out.extend(match c.get("name").str() {
            Some("run_shell_command") => within(call(c.get("id"), a.get("command").str().map(String::from), Vec::new()),
                                                if a.get("dir_path").is_null() { a.get("directory") } else { a.get("dir_path") }),
            Some("read_file") => call(c.get("id"), None, strs(&[a.get("file_path")])),
            Some("write_file" | "replace") => wrote(c.get("id"), strs(&[a.get("file_path")])),
            Some("read_many_files") => call(c.get("id"), None, a.get("include").arr().iter().chain(a.get("paths").arr()).filter_map(Value::str).map(String::from).collect()),
            Some("grep_search") => call(c.get("id"), None, strs(&[a.get("dir_path"), a.get("include_pattern")])),
            _ => None,
        });
    }
    out
}

/// opencode's, as Corral's plugin passes them: {id, tool, args}.
fn plugin_call(c: &Value) -> Option<Call> {
    let a = c.get("args");
    let id = c.get("id").str()?.to_string();
    match c.get("tool").str()? {
        "bash" => Some(Call { id, shell: Some(a.get("command").str()?.to_string()), cwd: a.get("workdir").str().map(String::from), ..Call::default() }),
        "read" => Some(Call { id, paths: a.get("filePath").str().map(String::from).into_iter().collect(), ..Call::default() }),
        "write" | "edit" => Some(Call { id, writes: a.get("filePath").str().map(String::from).into_iter().collect(), ..Call::default() }),
        "grep" => Some(Call { id, paths: [a.get("path"), a.get("include")].iter().filter_map(|v| v.str()).map(String::from).collect(), ..Call::default() }),
        _ => None,
    }
}

/// A command given as the words it runs: what `sh -c` runs, else the words joined.
fn argv_command(words: &Value) -> Option<String> {
    let w: Vec<&str> = words.arr().iter().filter_map(Value::str).collect();
    match w.as_slice() {
        [] => None,
        [sh, flag, script, ..] if is_shell(base(sh)) && flag.starts_with('-') && flag.ends_with('c') => Some(script.to_string()),
        _ => Some(w.join(" ")),
    }
}

/// Whether a shell command runs R, Python, DuckDB or a SQL client.
pub(crate) fn runs_code(cmd: &str, cwd: Option<&Path>) -> bool {
    !found(&Call { shell: Some(cmd.into()), cwd: cwd.map(|d| d.display().to_string()), ..Call::default() }).runs.is_empty()
}

/// What a call did outside Corral.
pub(crate) fn found(call: &Call) -> Found {
    let mut f = Found::default();
    let here = call.cwd.as_deref().map(PathBuf::from);
    if let Some(cmd) = &call.shell {
        // Where each command runs, and the variables set before it, for the files it names:
        // a subshell's or `sh -c`'s own, from its parent's as it starts, so that its `cd`
        // stays in it.
        let mut scopes: std::collections::HashMap<Vec<u32>, Shell> = std::collections::HashMap::new();
        for part in parts(cmd, 0) {
            if !scopes.contains_key(&part.scope) {
                let parent = (0..part.scope.len()).rev().find_map(|k| scopes.get(&part.scope[..k]).cloned());
                scopes.insert(part.scope.clone(), parent.unwrap_or_else(|| (here.clone(), Vec::new())));
            }
            let Some((dir, vars)) = scopes.get_mut(&part.scope) else { continue };
            let words = part.words;
            if words.is_empty() {
                for (name, value) in part.sets {
                    let value = expand(&value, vars);
                    vars.push((name, value));
                }
                continue;
            }
            match base(&words[0]) {
                "cd" | "pushd" => {
                    *dir = match words.get(1).map(|w| expand(w, vars)) {
                        None => Some(env::home()),
                        Some(to) if to == "-" => None,
                        Some(to) => Some(PathBuf::from(located(dir.as_deref(), &to))).filter(|p| p.is_absolute()),
                    };
                    continue;
                }
                "export" => {
                    for (name, value) in words[1..].iter().filter_map(|w| w.split_once('=').filter(|_| is_assignment(w))) {
                        let value = expand(value, vars);
                        vars.push((name.to_string(), value));
                    }
                    continue;
                }
                _ => {}
            }
            let named = |w: &String| expand(w, vars);
            // What it writes first: `> fit.py` happens before the command runs, and a script
            // that ran earlier in this call and is written now was changed after it ran. Its
            // words with the variables put in, so that `cp a.csv "$OUT"` writes the file.
            let (written, removed) = changes(&words.iter().map(named).collect::<Vec<_>>(), dir.as_deref());
            let touched: Vec<String> = written.iter().chain(&removed).map(|w| located(dir.as_deref(), w)).collect();
            f.rewritten.extend(touched.iter().filter(|t| f.scripts.contains(t)).cloned());
            if let Some(p) = runs(&words) {
                for s in script_files(&words) {
                    let s = located(dir.as_deref(), &named(&s));
                    if !f.scripts.contains(&s) {
                        f.scripts.push(s);
                        f.script_with.push(p.clone());
                    }
                }
                f.runs.push(p);
            }
            if READERS.contains(&base(&words[0])) {
                f.reads.extend(operands(&words).iter().map(named).filter(|a| is_data(a)));
            }
            f.writes.extend(written.into_iter().filter(|w| is_data(w)));
            f.removes.extend(removed.into_iter().filter(|w| is_data(w)));
            f.touched.extend(touched);
        }
        // Codex's patches, given to its shell.
        if cmd.contains("*** Begin Patch") {
            let (written, removed) = patch_files(cmd);
            f.writes.extend(written.iter().filter(|w| is_data(w)).cloned());
            f.removes.extend(removed.iter().filter(|w| is_data(w)).cloned());
            f.touched.extend(written.iter().chain(&removed).map(|w| located(here.as_deref(), w)));
        }
    }
    f.reads.extend(call.paths.iter().filter(|p| is_data(p)).cloned());
    f.writes.extend(call.writes.iter().filter(|p| is_data(p)).cloned());
    f.removes.extend(call.removes.iter().filter(|p| is_data(p)).cloned());
    f.touched.extend(call.writes.iter().chain(&call.removes).map(|w| located(here.as_deref(), w)));
    for list in [&mut f.reads, &mut f.writes, &mut f.removes, &mut f.rewritten] {
        let mut seen = HashSet::new();
        list.retain(|x| seen.insert(x.clone()));
    }
    f
}

/// A shell's folder, when it is known, and the variables set in it.
type Shell = (Option<PathBuf>, Vec<(String, String)>);

/// A path as a command names it, from the folder it runs in: whole when that is known (or
/// the path is whole, or under ~/), as given otherwise; without its `.` and `..`, so that
/// `./a.R` run in /p and /p/a.R written are the same file.
fn located(dir: Option<&Path>, path: &str) -> String {
    let whole = match (path.strip_prefix("~/"), dir) {
        (Some(rest), _) => env::home().join(rest),
        (None, _) if Path::new(path).is_absolute() => PathBuf::from(path),
        (None, Some(d)) => d.join(path),
        (None, None) => return path.to_string(),
    };
    let mut out = PathBuf::new();
    for part in whole.components() {
        match part {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out.display().to_string()
}

/// A word with the variables a command set before it (`$S`, `${S}`) put in; others stay.
fn expand(word: &str, vars: &[(String, String)]) -> String {
    if !word.contains('$') {
        return word.to_string();
    }
    let mut out = word.to_string();
    // The last one set wins; longer names first, so that $SS isn't read as $S.
    let mut known: Vec<&(String, String)> = vars.iter().rev().collect();
    known.sort_by_key(|(name, _)| std::cmp::Reverse(name.len()));
    for (name, value) in known {
        out = out.replace(&format!("${{{name}}}"), value);
        let mut from = 0;
        while let Some(i) = out[from..].find(&format!("${name}")).map(|i| i + from) {
            let end = i + 1 + name.len();
            if out[end..].chars().next().is_some_and(|c| c.is_ascii_alphanumeric() || c == '_') {
                from = end;
                continue;
            }
            out.replace_range(i..end, value);
            from = i + value.len();
        }
    }
    out
}

/// The script files a command that runs analysis runs, if it names them: `Rscript a.R`,
/// `R -f a.R`, `python -u a.py`, `uv run a.py`, `./a.R`, each `-f` of psql's (`psql -f
/// a.sql -f b.sql`), or a script given on its input (`R --vanilla < a.R`, `sqlite3 x.db <
/// q.sql`). Not code given inline (`-e`, `-c`), a module (`-m`), or what follows a lone `-`:
/// the code comes on its input, and `python3 - a.R <<'EOF'` gives it a.R as an argument.
fn script_files(words: &[String]) -> Vec<String> {
    script_file(words).map_or_else(Vec::new, |(first, more)| std::iter::once(first).chain(more).collect())
}

/// script_files(), as the first and the rest.
fn script_file(words: &[String]) -> Option<(String, Vec<String>)> {
    let program = base(&words[0]);
    if RUNNERS.contains(&program) && words.get(1).map(String::as_str) == Some("run") {
        let mut i = 2;
        while let Some(o) = words.get(i).filter(|w| w.starts_with('-')) {
            i += if RUNNER_VALUES.contains(&o.as_str()) { 2 } else { 1 };
        }
        let command = words.get(i..).filter(|c| !c.is_empty())?;
        return if is_script(&command[0]) { Some((command[0].clone(), Vec::new())) } else { script_file(command) };
    }
    if is_script(program) && words[0].contains('/') {
        return Some((words[0].clone(), Vec::new()));
    }
    let python = is_python(program) || matches!(program, "ipython" | "ipython3");
    let (mut named, mut input, mut inline, mut i) = (None, None, false, 1);
    let mut on_input = false;
    let mut more = Vec::new();
    while let Some(w) = words.get(i).map(String::as_str) {
        i += 1;
        if let Some(t) = redirected_output(w) {
            i += usize::from(t.is_empty());
            continue;
        }
        if w.starts_with("<<") {
            inline = true;
            i += usize::from(matches!(w, "<<" | "<<-"));
            continue;
        }
        if let Some(f) = w.strip_prefix('<') {
            input = if f.is_empty() { words.get(i).cloned() } else { Some(f.to_string()) };
            i += usize::from(f.is_empty());
            continue;
        }
        // psql and duckdb run each file they are given, in order.
        if named.is_some() && matches!(program, "psql" | "duckdb") && matches!(w, "-f" | "--file") {
            more.extend(words.get(i).cloned());
            i += 1;
            continue;
        }
        if named.is_some() || inline || on_input {
            continue;
        }
        match w {
            "-" if program == "Rscript" || python => on_input = true,
            "-e" | "--expr" if program == "Rscript" => inline = true,
            "-c" | "-m" if python => inline = true,
            "-W" | "-X" | "-Q" if python => i += 1,
            "-f" | "--file" if matches!(program, "R" | "psql" | "duckdb") => {
                named = words.get(i).cloned();
                i += 1;
            }
            "-init" if matches!(program, "sqlite3" | "duckdb") => {
                named = words.get(i).cloned();
                i += 1;
            }
            _ if w.starts_with("--file=") && matches!(program, "R" | "psql") => named = Some(w["--file=".len()..].to_string()),
            // Rscript's and Python's first word that isn't an option.
            _ if !w.starts_with('-') && (program == "Rscript" || python) => named = Some(w.to_string()),
            _ => {}
        }
    }
    if inline {
        return None;
    }
    named.or(input.filter(|f| is_script(f) || f.to_ascii_lowercase().ends_with(".sql"))).map(|first| (first, more))
}

/// Analysis code a command line would run, read before it runs (crate::gate): a script of
/// R's or Python's it names, or the code it gives the interpreter itself.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Planned {
    /// The program, as the audit log names it ("Rscript", "uv run python3").
    pub program: String,
    /// "r" or "python".
    pub lang: &'static str,
    /// The folder it runs in, when known.
    pub dir: Option<PathBuf>,
    /// The script it runs, whole when its folder is known: None for code given inline.
    pub file: Option<String>,
    /// The code itself: given with -e or -c, on its input in a here-document, or written
    /// into the script earlier in the same command line (`cat > a.R <<'EOF'`). None for a
    /// script to read as it is now.
    pub code: Option<String>,
    /// Whether the command sets a variable for it (`REGISTER=1 Rscript weekly.R`, an
    /// `export` before it): what it does isn't all in its code.
    pub told: bool,
}

/// How deep `sh -c '…'` inside `sh -c '…'` is followed by planned().
const PLANNED_DEPTH: usize = 3;

/// The R and Python code a shell command would run (Planned), from the folder it starts
/// in: the common forms agents use (`Rscript a.R`, `python3 -c "…"`, `python3 - <<'EOF'`,
/// `cat > a.R <<'EOF' … EOF; Rscript a.R`, `uv run python a.py`), its `cd` and variables
/// followed as found() follows them. SQL clients and DuckDB aren't read.
pub(crate) fn planned(cmd: &str, cwd: Option<&Path>) -> Vec<Planned> {
    planned_in(cmd, cwd.map(Path::to_path_buf), 0)
}

fn planned_in(cmd: &str, cwd: Option<PathBuf>, depth: usize) -> Vec<Planned> {
    let (text, bodies) = heredocs(cmd);
    let mut next_body = 0;
    let mut out = Vec::new();
    let mut scopes: std::collections::HashMap<Vec<u32>, Shell> = std::collections::HashMap::new();
    // What the command line wrote into a file from a here-document, by its whole path.
    let mut written: Vec<(String, String)> = Vec::new();
    // The shells that exported a variable, which what they run then gets.
    let mut exported: Vec<Vec<u32>> = Vec::new();
    for (part, inner) in split(&text) {
        let words = env::shell_words(&spaced_operators(&part));
        // The here-documents this part reads, in order.
        let opened = words.iter().filter(|w| w.starts_with("<<") && !w.starts_with("<<<")).count();
        let mine: Vec<String> = bodies.iter().skip(next_body).take(opened).cloned().collect();
        next_body += opened;
        if !scopes.contains_key(&inner) {
            let parent = (0..inner.len()).rev().find_map(|k| scopes.get(&inner[..k]).cloned());
            scopes.insert(inner.clone(), parent.unwrap_or_else(|| (cwd.clone(), Vec::new())));
        }
        let Some((dir, vars)) = scopes.get_mut(&inner) else { continue };
        let w = bare(&words);
        let Some(first) = w.first() else {
            for (name, value) in words.iter().filter_map(|a| a.split_once('=').filter(|_| is_assignment(a))) {
                let value = expand(value, vars);
                vars.push((name.to_string(), value));
            }
            continue;
        };
        let program = base(first);
        match program {
            "cd" | "pushd" => {
                *dir = match w.get(1).map(|x| expand(x, vars)) {
                    None => Some(env::home()),
                    Some(to) if to == "-" => None,
                    Some(to) => Some(PathBuf::from(located(dir.as_deref(), &to))).filter(|p| p.is_absolute()),
                };
                continue;
            }
            "export" => {
                exported.push(inner.clone());
                for (name, value) in w[1..].iter().filter_map(|x| x.split_once('=').filter(|_| is_assignment(x))) {
                    let value = expand(value, vars);
                    vars.push((name.to_string(), value));
                }
                continue;
            }
            "corral" => continue,
            _ => {}
        }
        let named: Vec<String> = w.iter().map(|x| expand(x, vars)).collect();
        let told = exported.iter().any(|s| inner.starts_with(s)) || words[..words.len() - w.len()].iter().any(|x| is_assignment(x));
        if is_shell(program) {
            let script = named.iter().position(|a| a.starts_with('-') && !a.starts_with("--") && a.ends_with('c')).and_then(|i| named.get(i + 1));
            if let Some(s) = script.filter(|_| depth < PLANNED_DEPTH) {
                out.extend(planned_in(s, dir.clone(), depth + 1).into_iter().map(|p| Planned { told: p.told || told, ..p }));
                continue;
            }
        }
        // A script written from a here-document: `cat > a.R <<'EOF'`, `tee a.py <<'EOF'`;
        // `>>` (tee -a) adds to what the file had, or what this line wrote into it before.
        if matches!(program, "cat" | "tee") && mine.len() == 1 {
            let appends = named.iter().any(|x| x.starts_with(">>")) || (program == "tee" && named.iter().any(|x| x == "-a" || x == "--append"));
            let (to, _) = changes(&named, dir.as_deref());
            for f in to {
                let path = located(dir.as_deref(), &f);
                let before = if appends {
                    written.iter().rev().find(|(p, _)| *p == path).map(|(_, c)| c.clone())
                        .or_else(|| std::fs::metadata(&path).ok().filter(|m| m.len() <= 1 << 20).and_then(|_| std::fs::read_to_string(&path).ok()))
                        .unwrap_or_default()
                } else {
                    String::new()
                };
                written.retain(|(p, _)| *p != path);
                written.push((path, before + &mine[0]));
            }
            continue;
        }
        let Some(ran) = runs(&named) else { continue };
        let command = interpreter_words(&named);
        let Some(head) = command.first() else { continue };
        let interpreter = base(head);
        // The script it names, its here-documents aside (`python3 load.py <<EOF` reads data).
        let mut plain: Vec<String> = Vec::new();
        let mut skip = false;
        for x in &named {
            if std::mem::take(&mut skip) {
                continue;
            }
            if x.starts_with("<<") && !x.starts_with("<<<") {
                skip = matches!(x.as_str(), "<<" | "<<-");
                continue;
            }
            plain.push(x.clone());
        }
        let script = script_files(&plain).into_iter().next().map(|f| located(dir.as_deref(), &f));
        let lang = match (interpreter, script.as_deref()) {
            ("Rscript" | "R" | "radian", _) => "r",
            (p, _) if is_python(p) || matches!(p, "ipython" | "ipython3") => "python",
            (_, Some(f)) if f.to_ascii_lowercase().ends_with(".r") => "r",
            (_, Some(f)) if f.to_ascii_lowercase().ends_with(".py") => "python",
            _ => continue,
        };
        // A module runs its own code: what it is given on its input is its data.
        if lang == "python" && runs_module(command) {
            continue;
        }
        let inline = inline_code(command, lang);
        let plan = |file: Option<String>, code: Option<String>| Planned { program: ran.clone(), lang, dir: dir.clone(), file, code, told };
        if let Some(code) = inline {
            out.push(plan(None, Some(code)));
        } else if let Some(f) = script {
            let code = written.iter().rev().find(|(p, _)| *p == f).map(|(_, c)| c.clone());
            out.push(plan(Some(f), code));
        } else if let Some(body) = mine.first() {
            out.push(plan(None, Some(body.clone())));
        }
    }
    out
}

/// A command's words from its interpreter on: without `uv run` and the like before it.
fn interpreter_words(words: &[String]) -> &[String] {
    if RUNNERS.contains(&base(&words[0])) && words.get(1).map(String::as_str) == Some("run") {
        let mut i = 2;
        while let Some(o) = words.get(i).filter(|w| w.starts_with('-')) {
            i += if RUNNER_VALUES.contains(&o.as_str()) { 2 } else { 1 };
        }
        return interpreter_words(words.get(i..).filter(|c| !c.is_empty()).unwrap_or(&[]));
    }
    words
}

/// The code an interpreter is given in its own words: each `-e` of R's (`Rscript -e 'a'
/// -e 'b'`), or Python's `-c`; None when there is none, or Python runs a module (`-m`).
fn inline_code(words: &[String], lang: &str) -> Option<String> {
    let mut parts = Vec::new();
    let mut i = 1;
    while let Some(w) = words.get(i).map(String::as_str) {
        i += 1;
        match w {
            "-e" | "--expr" if lang == "r" => {
                parts.extend(words.get(i).cloned());
                i += 1;
            }
            _ if lang == "r" && w.starts_with("--expr=") => parts.push(w["--expr=".len()..].to_string()),
            "-c" if lang == "python" => return words.get(i).cloned(),
            "-m" if lang == "python" => return None,
            "-W" | "-X" | "-Q" if lang == "python" => i += 1,
            // The code comes on its input, and what follows is its own. R says it doesn't
            // know that option and goes on to its `-e`, and IPython to its `-c`.
            "-" if is_python(base(&words[0])) || base(&words[0]) == "Rscript" => break,
            _ if lang == "python" && !w.starts_with('-') => return None,
            // The script: what follows is its own (`Rscript report.R -e utf-8`).
            _ if !w.starts_with('-') => break,
            _ => {}
        }
    }
    (!parts.is_empty()).then(|| parts.join("\n"))
}

/// Whether Python runs a module (`python3 -m pytest`): an option before any script or code.
fn runs_module(words: &[String]) -> bool {
    for w in words.iter().skip(1) {
        match w.as_str() {
            "-m" => return true,
            "-c" | "-" => return false,
            _ if w.starts_with('-') => {}
            _ => return false,
        }
    }
    false
}

/// A command's text with a space before a redirection written against a word, outside
/// quotes (`python3<<'PY'`, `cat>a.R`), so that its words split as the shell splits them.
/// Not after `&` or a number standing alone (`2>&1`, `&>log`), which belong to the operator.
fn spaced_operators(part: &str) -> String {
    let mut out = String::with_capacity(part.len() + 4);
    let (mut single, mut double, mut escaped) = (false, false, false);
    let (mut prev, mut before): (Option<char>, Option<char>) = (None, None);
    // A word's character: a digit counts only inside a word (python3), not as a whole fd.
    let against = |p: Option<char>, b: Option<char>| match p {
        Some(c) if c.is_ascii_digit() => b.is_some_and(|b| b.is_alphanumeric() || "._-/".contains(b)),
        Some(c) => c.is_alphanumeric() || ")'\"".contains(c),
        None => false,
    };
    for c in part.chars() {
        if escaped {
            escaped = false;
        } else {
            match c {
                '\\' if !single => escaped = true,
                '\'' if !double => single = !single,
                '"' if !single => double = !double,
                '<' | '>' if !single && !double && against(prev, before) => out.push(' '),
                _ => {}
            }
        }
        out.push(c);
        before = prev;
        prev = Some(c);
    }
    out
}

/// The files a simple command writes and those it deletes, as it names them: where its
/// output goes (`> out.csv`, `>> log.csv`), and what rm, unlink, shred, mv, cp, install,
/// tee, truncate and `sed -i` change. A copy or move into a folder writes the file there;
/// `dir` is the folder it runs in, when known, to see which folders exist.
fn changes(words: &[String], dir: Option<&Path>) -> (Vec<String>, Vec<String>) {
    let program = base(&words[0]);
    let (mut written, mut removed, mut args, mut target) = (Vec::new(), Vec::new(), Vec::new(), None);
    let (mut options, mut i) = (true, 1);
    let mut in_place = false;
    while let Some(w) = words.get(i).map(String::as_str) {
        i += 1;
        if let Some(t) = redirected_output(w) {
            let file = if t.is_empty() { i += 1; words.get(i - 1).map(String::as_str).unwrap_or("") } else { t };
            if !file.is_empty() && !file.starts_with('&') && !file.starts_with("/dev/") {
                written.push(file.to_string());
            }
            continue;
        }
        if w.starts_with("<<") {
            i += usize::from(matches!(w, "<<" | "<<-"));
            continue;
        }
        if w.starts_with('<') {
            i += usize::from(w == "<");
            continue;
        }
        if options && w == "--" {
            options = false;
            continue;
        }
        if options && w.starts_with('-') && w != "-" {
            match (program, w) {
                ("cp" | "mv" | "install", "-t" | "--target-directory") => {
                    target = words.get(i).cloned();
                    i += 1;
                }
                ("cp" | "mv" | "install", _) if w.starts_with("--target-directory=") => target = Some(w["--target-directory=".len()..].to_string()),
                ("cp" | "mv" | "install", "-S" | "--suffix") | ("install", "-m" | "-o" | "-g") | ("truncate", "-s" | "-r" | "--size" | "--reference") => i += 1,
                ("sed", _) if w.starts_with("-i") || w.starts_with("--in-place") => in_place = true,
                ("shred", _) if w == "-u" || w.starts_with("--remove") || (!w.starts_with("--") && w.contains('u')) => in_place = true,
                _ => {}
            }
            continue;
        }
        args.push(w.to_string());
    }
    match program {
        "rm" | "unlink" => removed = args,
        // shred writes over a file, and removes it with -u.
        "shred" => {
            written.extend(args.iter().cloned());
            if in_place {
                removed = args;
            }
        }
        "tee" | "truncate" => written.extend(args),
        "sed" if in_place => written.extend(operands(words)),
        "cp" | "mv" | "install" => {
            let named_folder = target.is_some();
            let (to, from) = match target {
                Some(t) => (t, args),
                None => match args.split_last() {
                    Some((to, from)) if !from.is_empty() => (to.clone(), from.to_vec()),
                    _ => return (written, removed),
                },
            };
            // A folder: one `-t` names, one written as a folder (`out/`), one several files go
            // into, or one that is there when the turn ends. Otherwise a name with an
            // extension (`mv new.tmp fit.py`) is the file it writes.
            let exists = || Some(PathBuf::from(located(dir, &to))).filter(|p| p.is_absolute()).is_some_and(|p| p.is_dir());
            let folder = named_folder || to.ends_with('/') || from.len() > 1 || exists();
            if !folder && (is_data(&to) || Path::new(base(&to)).extension().is_some()) {
                written.push(to);
            } else {
                written.extend(from.iter().map(|f| format!("{}/{}", to.trim_end_matches('/'), base(f))));
            }
            if program == "mv" {
                removed = from;
            }
        }
        _ => {}
    }
    (written, removed)
}

/// The files a patch of Codex's (`*** Begin Patch`) writes and those it deletes: a file it
/// moves is deleted where it was and written where it goes.
fn patch_files(patch: &str) -> (Vec<String>, Vec<String>) {
    let (mut written, mut removed) = (Vec::new(), Vec::new());
    for line in patch.lines().map(str::trim_end) {
        if let Some(p) = line.strip_prefix("*** Add File: ").or(line.strip_prefix("*** Update File: ")) {
            written.push(p.trim().to_string());
        } else if let Some(p) = line.strip_prefix("*** Move to: ") {
            // The file the update named moves: it is no longer there.
            removed.extend(written.pop());
            written.push(p.trim().to_string());
        } else if let Some(p) = line.strip_prefix("*** Delete File: ") {
            removed.push(p.trim().to_string());
        }
    }
    (written, removed)
}

/// A reader's files: its words that aren't options, what an option of grep, rg, ag, awk,
/// sed or jq takes (-A 2, -e PATTERN, awk's -v x=1, jq's --arg name value), the pattern or
/// program those take first (unless one came with -e or -f), or where its output goes
/// (`> out.csv`). A file it reads from its input (`< data.csv`) is one.
fn operands(words: &[String]) -> Vec<String> {
    let program = base(&words[0]);
    let pattern_first = matches!(program, "grep" | "egrep" | "fgrep" | "rg" | "ag" | "awk" | "gawk" | "mawk" | "sed" | "jq");
    let (mut out, mut inputs, mut given, mut options, mut i) = (Vec::new(), Vec::new(), false, true, 1);
    while let Some(w) = words.get(i).map(String::as_str) {
        i += 1;
        if let Some(target) = redirected_output(w) {
            // `> out.csv` names its file in the next word, `>out.csv` in its own.
            i += usize::from(target.is_empty());
        } else if w.starts_with("<<") {
            i += usize::from(matches!(w, "<<" | "<<-"));
        } else if let Some(file) = w.strip_prefix('<') {
            match file {
                "" => inputs.extend(words.get(i).cloned()),
                f => inputs.push(f.to_string()),
            }
            i += usize::from(file.is_empty());
        } else if options && w == "--" {
            options = false;
        } else if options && w.starts_with('-') && w != "-" {
            let (values, gives) = if pattern_first { option(program, w) } else { (0, false) };
            given |= gives;
            i += values;
        } else {
            out.push(w.to_string());
        }
    }
    if pattern_first && !given && !out.is_empty() {
        out.remove(0);
    }
    out.extend(inputs);
    out
}

/// How many words after it an option of grep, rg, ag, awk, sed or jq takes, and whether it
/// gives the pattern or program (`-e PATTERN`, `-f FILE`). `-A2` and `--context=2` carry
/// their value; in `-ie PATTERN` the last letter takes the next word.
fn option(program: &str, word: &str) -> (usize, bool) {
    let (grep, rg, awk) = (matches!(program, "grep" | "egrep" | "fgrep"), program == "rg", matches!(program, "awk" | "gawk" | "mawk"));
    if let Some(long) = word.strip_prefix("--") {
        if long.contains('=') {
            let name = long.split('=').next().unwrap_or("");
            return (0, matches!(name, "regexp" | "file" | "expression" | "from-file"));
        }
        let gives = match program {
            _ if grep || rg => matches!(long, "regexp" | "file"),
            "sed" => matches!(long, "expression" | "file"),
            "jq" => long == "from-file",
            _ if awk => long == "file",
            _ => false,
        };
        let one = gives || match program {
            _ if grep => matches!(long, "after-context" | "before-context" | "context" | "max-count" | "label" | "include" | "exclude"
                | "exclude-dir" | "exclude-from" | "devices" | "directories" | "binary-files" | "group-separator"),
            _ if rg => matches!(long, "after-context" | "before-context" | "context" | "max-count" | "glob" | "iglob" | "type" | "type-not"
                | "type-add" | "threads" | "max-columns" | "encoding" | "max-depth" | "sort" | "sortr" | "pre" | "replace"),
            "ag" => matches!(long, "after" | "before" | "context" | "max-count" | "ignore" | "depth" | "file-search-regex"),
            "sed" => long == "line-length",
            "jq" => long == "indent",
            _ if awk => matches!(long, "assign" | "field-separator"),
            _ => false,
        };
        let two = program == "jq" && matches!(long, "arg" | "argjson" | "slurpfile" | "rawfile");
        return (if two { 2 } else { usize::from(one) }, gives);
    }
    let letters: Vec<char> = word.chars().skip(1).collect();
    for (k, c) in letters.iter().enumerate() {
        let gives = match program {
            _ if grep || rg => matches!(c, 'e' | 'f'),
            "sed" => matches!(c, 'e' | 'f'),
            "jq" => *c == 'f',
            _ if awk => *c == 'f',
            _ => false,
        };
        let takes = gives || match program {
            _ if grep => matches!(c, 'A' | 'B' | 'C' | 'm' | 'd' | 'D'),
            _ if rg => matches!(c, 'A' | 'B' | 'C' | 'm' | 'g' | 't' | 'T' | 'j' | 'M' | 'E' | 'r'),
            "ag" => matches!(c, 'A' | 'B' | 'C' | 'm' | 'G'),
            "sed" => *c == 'l',
            "jq" => *c == 'L',
            _ if awk => matches!(c, 'v' | 'F'),
            _ => false,
        };
        if takes {
            return (usize::from(k + 1 == letters.len()), gives);
        }
    }
    (0, false)
}

/// Where a word sends a command's output, when it is a redirection: `>`, `>>`, `2>`, `&>`
/// or `>|`, with its file ("" when the file is the next word).
fn redirected_output(word: &str) -> Option<&str> {
    let rest = word.trim_start_matches(|c: char| c.is_ascii_digit());
    let rest = rest.strip_prefix('&').unwrap_or(rest).strip_prefix('>')?;
    let rest = rest.strip_prefix('>').unwrap_or(rest);
    Some(rest.strip_prefix('|').unwrap_or(rest))
}

/// The simple commands a command line runs, each as its words, as they run: without the
/// variables set before them, the programs that wrap them (env, timeout, nice…) or the
/// here-documents they read (the code sent to corral eval), and with what `sh -c` runs in
/// their place. Corral's own aren't among them.
fn parts(cmd: &str, depth: usize) -> Vec<Part> {
    scoped_parts(cmd, depth, &[])
}

/// parts(), each in `within`'s scope and its own subshells'.
fn scoped_parts(cmd: &str, depth: usize, within: &[u32]) -> Vec<Part> {
    let mut out = Vec::new();
    for (k, (part, inner)) in split(&without_heredocs(cmd)).into_iter().enumerate() {
        let scope: Vec<u32> = within.iter().chain(&inner).copied().collect();
        let words = env::shell_words(&part);
        let w = bare(&words);
        let Some(first) = w.first() else {
            // Variables set for the commands after it (`S=/tmp/x`).
            let sets = words.iter().filter_map(|a| a.split_once('=').filter(|_| is_assignment(a)))
                .map(|(n, v)| (n.to_string(), v.to_string())).collect::<Vec<_>>();
            if !sets.is_empty() && sets.len() == words.len() {
                out.push(Part { words: Vec::new(), sets, scope });
            }
            continue;
        };
        let program = base(first);
        if program == "corral" {
            continue;
        }
        if is_shell(program) {
            let script = w.iter().position(|a| a.starts_with('-') && !a.starts_with("--") && a.ends_with('c')).and_then(|i| w.get(i + 1));
            if let Some(s) = script.filter(|_| depth < SHELL_DEPTH) {
                // A shell of its own: what it changes stays in it.
                let mut child = scope.clone();
                child.push(SHELL_SCOPE + k as u32);
                out.extend(scoped_parts(s, depth + 1, &child));
                continue;
            }
        }
        out.push(Part { words: w.to_vec(), sets: Vec::new(), scope });
    }
    out
}

/// A simple command's words, or, with none, the variables it sets; and the subshells it
/// runs in, outermost first (none for the command line's own shell).
struct Part {
    words: Vec<String>,
    sets: Vec<(String, String)>,
    scope: Vec<u32>,
}

/// Where the ids of `sh -c`'s shells start, apart from those of a line's subshells.
const SHELL_SCOPE: u32 = 1 << 20;

fn is_shell(program: &str) -> bool {
    matches!(program, "sh" | "bash" | "zsh" | "dash" | "ksh")
}

/// A path's last part: the program `/usr/bin/python3` runs is python3.
fn base(word: &str) -> &str {
    word.rsplit('/').next().unwrap_or(word)
}

/// The text without the bodies of its here-documents (`<<EOF` … `EOF`): a `<<` outside
/// quotes starts one (`print(1 << 2)` in quoted code doesn't), and `<<<` is a string.
fn without_heredocs(cmd: &str) -> String {
    heredocs(cmd).0
}

/// without_heredocs(), with the bodies it left out, in the order they start.
fn heredocs(cmd: &str) -> (String, Vec<String>) {
    let mut out: Vec<&str> = Vec::new();
    let mut bodies: Vec<String> = Vec::new();
    let (mut single, mut double) = (false, false);
    let mut lines = cmd.lines();
    while let Some(line) = lines.next() {
        out.push(line);
        let mut ends: Vec<String> = Vec::new();
        let c: Vec<char> = line.chars().collect();
        let (mut i, mut escaped) = (0, false);
        while i < c.len() {
            let ch = c[i];
            i += 1;
            if escaped {
                escaped = false;
                continue;
            }
            match ch {
                '\\' if !single => escaped = true,
                '\'' if !double => single = !single,
                '"' if !single => double = !double,
                '<' if !single && !double && c.get(i) == Some(&'<') => {
                    i += 1;
                    if c.get(i) == Some(&'<') {
                        i += 1;
                        continue;
                    }
                    if c.get(i) == Some(&'-') {
                        i += 1;
                    }
                    while c.get(i).is_some_and(|x| x.is_whitespace()) {
                        i += 1;
                    }
                    // The word that ends it, whole (END-TEXT), without its quotes.
                    let (mut word, mut quote) = (String::new(), None);
                    while let Some(&x) = c.get(i) {
                        match quote {
                            Some(q) if x == q => quote = None,
                            Some(_) => word.push(x),
                            None if x == '\'' || x == '"' => quote = Some(x),
                            None if x == '\\' => {}
                            None if x.is_whitespace() || ";&|<>()".contains(x) => break,
                            None => word.push(x),
                        }
                        i += 1;
                    }
                    if !word.is_empty() {
                        ends.push(word);
                    }
                }
                _ => {}
            }
        }
        // The bodies, in order, up to the line that ends each.
        for end in ends {
            let mut text = String::new();
            for body in lines.by_ref() {
                if body.trim() == end {
                    break;
                }
                text.push_str(body);
                text.push('\n');
            }
            bodies.push(text);
        }
    }
    (out.join("\n"), bodies)
}

/// The text split where one command ends and another starts, outside quotes: ; & | new
/// lines, and the parentheses and backquotes around a subshell or a command's output. Each
/// part with the subshells it runs in, outermost first, by an id of their own in the text.
fn split(text: &str) -> Vec<(String, Vec<u32>)> {
    let (mut out, mut cur) = (Vec::new(), String::new());
    let (mut single, mut double, mut escaped, mut backquote) = (false, false, false, false);
    let (mut scope, mut ids): (Vec<u32>, u32) = (Vec::new(), 0);
    for c in text.chars() {
        if escaped {
            cur.push(c);
            escaped = false;
            continue;
        }
        match c {
            '\\' if !single => {
                escaped = true;
                cur.push(c);
            }
            '\'' if !double => {
                single = !single;
                cur.push(c);
            }
            '"' if !single => {
                double = !double;
                cur.push(c);
            }
            ';' | '&' | '|' | '\n' | '(' | ')' | '`' if !single && !double => {
                out.push((std::mem::take(&mut cur), scope.clone()));
                let opens = c == '(' || (c == '`' && !backquote);
                if opens {
                    ids += 1;
                    scope.push(ids);
                } else if c == ')' || c == '`' {
                    scope.pop();
                }
                if c == '`' {
                    backquote = !backquote;
                }
            }
            _ => cur.push(c),
        }
    }
    out.push((cur, scope));
    out.into_iter().map(|(p, s)| (p.trim().trim_end_matches('$').trim().to_string(), s)).filter(|(p, _)| !p.is_empty()).collect()
}

/// `NAME=value`, a variable set for the command after it.
fn is_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        name.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_') && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

/// A command's words without the variables set before it and the programs that run it
/// (env, timeout 5, nice -n 5, nohup, command, exec, time).
fn bare(words: &[String]) -> &[String] {
    let mut w = words;
    loop {
        let Some(first) = w.first() else { return w };
        if is_assignment(first) {
            w = &w[1..];
            continue;
        }
        // The options a wrapper takes, and those of them that take a value.
        let (options, with_value): (bool, &[&str]) = match base(first) {
            "env" => (true, &["-u", "--unset", "-C", "--chdir", "-S", "--split-string"]),
            "timeout" => (true, &["-s", "--signal", "-k", "--kill-after"]),
            "nice" => (true, &["-n", "--adjustment"]),
            "nohup" | "command" | "exec" | "time" => (true, &[]),
            _ => return w,
        };
        let wrapper = base(first);
        w = &w[1..];
        while let Some(a) = w.first().filter(|a| options && (a.starts_with('-') || (wrapper == "env" && is_assignment(a)))) {
            w = &w[if with_value.contains(&a.as_str()) { 2 } else { 1 }.min(w.len())..];
        }
        // timeout's duration.
        if wrapper == "timeout" && !w.is_empty() {
            w = &w[1..];
        }
    }
}

fn is_python(program: &str) -> bool {
    program == "python" || ["python2", "python3"].iter().any(|p| program.strip_prefix(p).is_some_and(|v| v.chars().all(|c| c.is_ascii_digit() || c == '.')))
}

fn is_interpreter(program: &str) -> bool {
    INTERPRETERS.contains(&program) || is_python(program)
}

/// A script that runs as a program (`./clean.R`, `analysis.py`).
fn is_script(word: &str) -> bool {
    let w = word.to_ascii_lowercase();
    w.ends_with(".r") || w.ends_with(".py")
}

/// The program a command ran analysis with, if it did: R, Python, DuckDB or a SQL client,
/// or a script of theirs, directly or through `uv run` and the like. Not installing
/// packages, making an environment, asking a version or building an R package.
fn runs(words: &[String]) -> Option<String> {
    let program = base(&words[0]);
    if RUNNERS.contains(&program) && words.get(1).map(String::as_str) == Some("run") {
        // The command after the runner's options, judged as it would be alone.
        let mut i = 2;
        while let Some(o) = words.get(i).filter(|w| w.starts_with('-')) {
            i += if RUNNER_VALUES.contains(&o.as_str()) { 2 } else { 1 };
        }
        let command = words.get(i..).filter(|c| !c.is_empty())?;
        if is_script(&command[0]) {
            return Some(format!("{program} run {}", base(&command[0])));
        }
        return runs(command).map(|r| format!("{program} run {r}"));
    }
    if is_script(program) && words[0].contains('/') {
        return Some(program.to_string());
    }
    if !is_interpreter(program) && !SQL_CLIENTS.contains(&program) {
        return None;
    }
    let rest: Vec<&str> = words[1..].iter().map(String::as_str).collect();
    let setup = match rest.as_slice() {
        [] => false,
        ["CMD", ..] if program == "R" => true,
        ["--version" | "-V" | "--help" | "-h" | "-version" | "-help"] => true,
        ["-m", module, ..] => matches!(*module, "pip" | "venv" | "ensurepip" | "virtualenv"),
        _ => false,
    };
    (!setup).then(|| program.to_string())
}

/// Whether a path, or a pattern of paths, names a data file.
pub(crate) fn is_data(path: &str) -> bool {
    // A pattern (`x\|\.xlsx`) isn't a file.
    if path.contains(['\\', '|', '^', '$']) {
        return false;
    }
    let name = base(path).to_ascii_lowercase();
    let name = ["gz", "bz2", "xz", "zst", "zip"].iter()
        .find_map(|c| name.strip_suffix(&format!(".{c}")).map(String::from)).unwrap_or(name);
    name.rsplit_once('.').is_some_and(|(stem, ext)| !stem.is_empty() && DATA_EXTENSIONS.contains(&ext))
}

/// The ids of the calls already in the audit log for this pane.
fn recorded_ids(log: &str, pane: &str) -> HashSet<String> {
    // And the commands Corral stopped before they ran (crate::gate): not something the
    // agent did.
    let stopped = |l: &str| l.contains(r#""lang":"gate""#) && (l.contains(r#""decision":"refused""#) || l.contains(r#""decision":"not approved""#));
    log.lines().filter(|l| l.contains(r#""decision":"outside""#) || stopped(l))
        .filter_map(|l| crate::json::parse(l).ok())
        .filter(|e| e.get("agent_pane").str() == Some(pane))
        .filter_map(|e| e.get("call").str().map(String::from))
        .collect()
}

/// Records in the audit log what `pane`'s agent did outside Corral since its record was last
/// read (the turn that just ended, turns the user interrupted before it, its subagents),
/// each call once, and returns the entries. Corral's place in each record moves on only
/// once every entry went in: a line that couldn't be written is tried again next turn, and
/// the calls already in the log aren't written twice.
pub(crate) fn record_turn(agent: &str, input: &Value, pane: &str, log: &str, root: Option<&Path>) -> Vec<Value> {
    let seen = recorded_ids(log, pane);
    let (calls, moved) = turn_calls(input, &env::read_json(&cursor_file()));
    // Calls opencode's plugin couldn't pass (too many in one turn), in batches it names:
    // each counted once, so that the record says it is incomplete.
    let unread: Vec<(String, f64)> = input.get("tool_calls_dropped").arr().iter()
        .filter_map(|b| Some((b.get("id").str()?.to_string(), b.get("n").num().filter(|n| *n >= 1.0)?)))
        .filter(|(id, _)| !seen.contains(id))
        .collect();
    // Each call where it ran: its folder as its record says (under the agent's, when given
    // from there), else the agent's.
    let calls: Vec<(Call, Found)> = calls.into_iter()
        .map(|mut c| {
            c.cwd = match (c.cwd.take(), root) {
                (Some(d), Some(r)) if !Path::new(&d).is_absolute() => Some(r.join(d).display().to_string()),
                (Some(d), _) => Some(d),
                (None, r) => r.map(|r| r.display().to_string()),
            };
            let f = found(&c);
            (c, f)
        })
        .collect();
    // A script the agent changed after it ran: later in the same call, or in a later call of
    // the same record (a subagent's calls aren't in order with the session's). Its copy,
    // from the end of the turn, may not be what ran.
    let changed_after = |at: usize, script: &str| {
        let (call, f) = &calls[at];
        f.rewritten.iter().any(|t| t == script)
            || calls[at + 1..].iter().any(|(c, f)| c.subagent == call.subagent && f.touched.iter().any(|t| t == script))
    };
    let calls: Vec<(Call, Found, Vec<bool>)> = calls.iter().enumerate()
        .filter(|(_, (c, f))| !seen.contains(&c.id) && !f.is_empty())
        .map(|(at, (c, f))| (c.clone(), f.clone(), f.scripts.iter().map(|s| changed_after(at, s)).collect()))
        .collect();
    // Copies no line named in the days the log keeps go, every turn.
    prune_kept();
    if calls.is_empty() && unread.is_empty() {
        save_cursors(moved, true);
        return Vec::new();
    }
    let sensitive = crate::profile::local_only(root);
    let console = crate::profile::console_here();
    // The project, as `corral eval` names it: the folder the console started in, else
    // where the agent works.
    let project = console.as_ref().and_then(|s| s.get("started_in").str().or(s.get("cwd").str()).map(PathBuf::from))
        .or_else(|| root.map(Path::to_path_buf))
        .map(|d| crate::audit::project_of(&d));
    // What every entry carries: whose call it was, where, and in which session.
    let entry = |lang: &str, call: &str, code: String| {
        let mut e = obj(vec![
            ("decision", "outside".into()),
            ("lang", lang.into()),
            ("agent", agent.into()),
            ("agent_pane", pane.into()),
            ("workspace", env::current_workspace().map(Value::from).unwrap_or(Value::Null)),
            ("call", call.into()),
            ("code", code.into()),
        ]);
        if let Some(s) = &console {
            e.set("session", s.get("id").clone());
            e.set("session_started", s.get("started").clone());
        }
        if let Some(p) = &project {
            e.set("project", p.as_str().into());
        }
        e
    };
    let mut all_in = true;
    for (id, n) in &unread {
        let mut e = entry("shell", id, format!("{n} tool calls not read: too many in one turn"));
        e.set("unread", (*n).into());
        all_in &= crate::audit::record(e);
    }
    let mut done: HashSet<String> = HashSet::new();
    let mut out = Vec::new();
    for (call, f, edited) in calls {
        if !done.insert(call.id.clone()) {
            continue;
        }
        let list = |v: &[String]| Value::Arr(v.iter().map(|s| Value::from(s.as_str())).collect());
        let changed = || f.writes.iter().chain(&f.removes).cloned().collect::<Vec<_>>().join(", ");
        let (lang, code) = match &call.shell {
            // A command that only wrote or deleted data files: their names, not what it wrote
            // in them (a here-document's rows, an echo's values).
            Some(_) if f.runs.is_empty() && f.reads.is_empty() => ("shell", changed()),
            Some(cmd) => ("shell", cmd.clone()),
            None if call.writes.is_empty() && call.removes.is_empty() => ("read", call.paths.join(", ")),
            // The files its own tool wrote or deleted, not what it wrote in them.
            None => ("write", call.writes.iter().chain(&call.removes).cloned().collect::<Vec<_>>().join(", ")),
        };
        let mut e = entry(lang, &call.id, code);
        if !f.runs.is_empty() {
            e.set("runs", list(&f.runs));
        }
        if !f.scripts.is_empty() {
            let scripts: Vec<Value> = f.scripts.iter().zip(&f.script_with).zip(edited).map(|((s, with), after)| {
                let (mut v, _) = kept_script(Path::new(s), root);
                // What ran it, when that isn't the script itself (`./a.R`).
                if with != base(s) {
                    v.set("with", with.as_str().into());
                }
                if after {
                    v.set("edited_after", true.into());
                }
                v
            }).collect();
            e.set("scripts", Value::Arr(scripts));
        }
        if !f.reads.is_empty() {
            e.set("reads", list(&f.reads));
        }
        if !f.writes.is_empty() {
            e.set("writes", list(&f.writes));
        }
        if !f.removes.is_empty() {
            e.set("removes", list(&f.removes));
        }
        if call.earlier {
            e.set("earlier_turn", true.into());
        }
        if let Some(id) = &call.subagent {
            e.set("subagent", id.as_str().into());
        }
        if sensitive {
            e.set("sensitive", true.into());
        }
        all_in &= crate::audit::record(e.clone());
        out.push(e);
    }
    save_cursors(moved, all_in);
    out
}

/// Where the scripts agents ran are kept, each as it was once its turn ended, by its SHA-256.
pub(crate) fn kept_dir() -> PathBuf {
    env::state_dir().join("scripts")
}

/// A script the agent ran, for its line: where it is (from the project, or ~/…), its
/// SHA-256 and size, and a copy kept by that SHA-256 (the same script, run again, once);
/// or that it wasn't there when the turn ended. Also returns whether a copy is kept.
pub(crate) fn kept_script(path: &Path, root: Option<&Path>) -> (Value, bool) {
    let shown = match root.and_then(|r| path.strip_prefix(r).ok()) {
        Some(rel) if !rel.as_os_str().is_empty() => rel.display().to_string(),
        _ => crate::profile::short(path),
    };
    let missing = || (obj(vec![("path", shown.as_str().into()), ("missing", true.into())]), false);
    // A script whose folder isn't known can't be found: not from where this hook runs.
    let Some(size) = std::fs::metadata(path).ok().filter(|m| path.is_absolute() && m.is_file()).map(|m| m.len()) else { return missing() };
    // One too large to keep is named by its SHA-256, read a part at a time.
    if size > KEPT_MOST {
        let Ok(mut f) = std::fs::File::open(path) else { return missing() };
        let (mut hash, mut buf) = (crate::sha256::Sha256::new(), vec![0u8; 1 << 16]);
        loop {
            match f.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => hash.update(&buf[..n]),
                Err(_) => return missing(),
            }
        }
        let sha: String = hash.finish().iter().map(|b| format!("{b:02x}")).collect();
        return (obj(vec![("path", shown.into()), ("sha256", sha.into()), ("bytes", (size as f64).into()), ("kept", false.into())]), false);
    }
    let Ok(body) = std::fs::read(path) else { return missing() };
    let sha = crate::sha256::sha256_hex(&body);
    let mut v = obj(vec![("path", shown.into()), ("sha256", sha.as_str().into()), ("bytes", (body.len() as f64).into())]);
    let dir = kept_dir();
    env::make_private(&dir);
    let copy = dir.join(format!("{sha}.{}", kept_ext(path)));
    // Kept already: it stays as long as a line names it again.
    let kept = match std::fs::File::options().write(true).open(&copy) {
        Ok(f) => {
            let _ = f.set_modified(SystemTime::now());
            true
        }
        Err(_) => env::write_private(&copy, &body).is_ok(),
    };
    if !kept {
        v.set("kept", false.into());
    }
    (v, kept)
}

/// A kept copy's extension: the script's own, for R, Python and SQL.
fn kept_ext(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref() {
        Some("r") => "R",
        Some("py") => "py",
        Some("sql") => "sql",
        Some("ipy") => "ipy",
        _ => "txt",
    }
}

/// Where the copy of a script a line names was kept, from its `scripts` entry: None when
/// none was (it was gone, too large, or couldn't be written).
pub(crate) fn copy_path(script: &Value) -> Option<PathBuf> {
    let sha = script.get("sha256").str()?;
    if script.get("kept") == &Value::Bool(false) {
        return None;
    }
    Some(kept_dir().join(format!("{sha}.{}", kept_ext(Path::new(script.get("path").str()?)))))
}

/// The copy of a script a line names, if it is still kept (it goes after audit_days).
pub(crate) fn kept_copy(script: &Value) -> Option<PathBuf> {
    copy_path(script).filter(|p| p.is_file())
}

/// The language of a script a line names, by its extension: "r" or "python".
pub(crate) fn script_lang(script: &Value) -> Option<&'static str> {
    match kept_ext(Path::new(script.get("path").str()?)) {
        "R" => Some("r"),
        "py" | "ipy" => Some("python"),
        _ => None,
    }
}

/// Lets go of the copies of scripts no line named in the days the audit log keeps.
fn prune_kept() {
    let Some(days) = crate::audit::keep_days() else { return };
    let old = unix_now().saturating_sub(days.max(0) as u64 * 86_400);
    for entry in std::fs::read_dir(kept_dir()).into_iter().flatten().flatten() {
        if modified(&entry.path()).is_some_and(|t| t < old) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// The line for the user at the end of a turn in a sensitive project, when the agent did
/// something outside Corral: whatever those calls returned went to the model without
/// Corral's rules. Corral reads the calls the agent made, not whether each one worked.
pub(crate) fn line_for_user(entries: &[Value]) -> Option<Value> {
    let runs = entries.iter().filter(|e| !e.get("runs").arr().is_empty()).count();
    let mut files: Vec<&str> = entries.iter().flat_map(|e| e.get("reads").arr().iter().filter_map(Value::str)).collect();
    files.dedup();
    // What it wrote or deleted didn't reach the model: the line is about what did.
    if runs == 0 && files.is_empty() {
        return None;
    }
    let mut did = Vec::new();
    if runs > 0 {
        did.push(trf!("ran {runs} command(s) with R, Python, DuckDB or a SQL client outside Corral", "corrió {runs} comando(s) con R, Python, DuckDB o un cliente SQL fuera de Corral"));
    }
    if !files.is_empty() {
        let shown: Vec<&str> = files.iter().take(3).copied().collect();
        let more = if files.len() > 3 { "…" } else { "" };
        did.push(trf!("opened data files itself ({}{more})", "abrió archivos de datos por su cuenta ({}{more})", shown.join(", ")));
    }
    let and = tr(" and ", " y ");
    let line = trf!("! In this sensitive project the agent {}: whatever they returned went to the model without Corral's rules. corral audit --summary",
                    "! En este proyecto sensible el agente {}: lo que hayan devuelto llegó al modelo sin las reglas de Corral. corral audit --summary",
                    did.join(and));
    Some(obj(vec![("systemMessage", line.into())]))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the gate reads before a command runs: the forms agents use, from real logs.
    #[test]
    fn the_code_a_command_would_run_is_found_before_it_runs() {
        let p = |cmd: &str| planned(cmd, Some(Path::new("/p")));
        // A script, from where the command runs.
        let got = p("cd sub && Rscript scripts/a.R > logs/a.txt 2>&1; echo \"exit $?\"");
        assert_eq!(got.len(), 1);
        assert_eq!((got[0].lang, got[0].file.as_deref(), got[0].code.as_deref()), ("r", Some("/p/sub/scripts/a.R"), None));
        assert_eq!(got[0].dir.as_deref(), Some(Path::new("/p/sub")));
        // Code given inline: each -e of R's, Python's -c.
        let got = p("Rscript -e 'x <- 1' -e 'print(Sys.getenv(\"DB_PASSWORD\"))'");
        assert_eq!(got[0].code.as_deref(), Some("x <- 1\nprint(Sys.getenv(\"DB_PASSWORD\"))"));
        let got = p("cd /q/outputs && python3 -c \"\nimport json\nprint(json.load(open('a.json')))\n\"");
        assert_eq!((got[0].lang, got[0].dir.as_deref()), ("python", Some(Path::new("/q/outputs"))));
        assert!(got[0].code.as_deref().unwrap().contains("json.load"), "{got:?}");
        // A here-document on its input.
        let got = p("cd /q && python3 - <<'EOF'\nimport os\nprint(os.environ['TOKEN'])\nEOF\necho done");
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].code.as_deref(), Some("import os\nprint(os.environ['TOKEN'])\n"));
        assert_eq!(p("R --vanilla --quiet <<EOF\nunlink('x')\nEOF")[0].code.as_deref(), Some("unlink('x')\n"));
        // A script written earlier in the same command line: what it will be, not what it is.
        let got = p("S=/tmp/s && mkdir -p $S && cat > $S/fit.R <<'EOF'\nreadRenviron('.Renviron')\nEOF\nRscript $S/fit.R");
        assert_eq!((got[0].file.as_deref(), got[0].code.as_deref()), (Some("/tmp/s/fit.R"), Some("readRenviron('.Renviron')\n")));
        // Through uv run, and inside sh -c.
        let got = p("uv run --with pandas python -c 'import shutil; shutil.rmtree(\"out\")'");
        assert_eq!((got[0].program.as_str(), got[0].lang), ("uv run python", "python"));
        assert!(got[0].code.as_deref().unwrap().contains("rmtree"));
        assert_eq!(p("bash -lc 'cd sub && Rscript a.R'")[0].file.as_deref(), Some("/p/sub/a.R"));
        // Whether a variable set for it tells it something its code doesn't.
        for told in ["REGISTER=1 Rscript a.R", "export REGISTER=1; Rscript a.R", "env REGISTER=1 timeout 60 python3 a.py", "REGISTER=1 bash -c 'Rscript a.R'"] {
            assert!(p(told)[0].told, "{told}");
        }
        for not in ["cd sub && timeout 60 Rscript a.R x=1", "S=scripts; Rscript $S/a.R", "(export REGISTER=1; Rscript b.R); Rscript a.R"] {
            assert!(!p(not).last().unwrap().told, "{not}");
        }
        // A module, a script reading data on its input, a version, nothing to read.
        assert!(p("python3 -m pytest -q").is_empty());
        assert_eq!(p("python3 load.py <<EOF\n1,2\nEOF")[0].code, None, "the here-document is its data");
        assert!(p("Rscript --version; git status; head -5 data/x.csv").is_empty());
        assert!(p("corral eval 'Sys.getenv(\"X\")'").is_empty(), "Corral's own: judged there");
        assert!(p("cd sub && corral run a.R one > a.log 2>&1; corral run -e 'Sys.getenv(\"X\")'").is_empty());
        // An operator against the program's name, a module given a here-document as data,
        // a script's own -e, and a script a here-document adds to.
        assert_eq!(p("python3<<'PY'\nimport os\nos.remove('x')\nPY")[0].code.as_deref(), Some("import os\nos.remove('x')\n"));
        assert!(p("python3 -m pytest -q <<'EOF'\nos.remove('x')\nEOF").is_empty());
        let got = p("Rscript report.R -e utf-8");
        assert_eq!((got[0].file.as_deref(), got[0].code.as_deref()), (Some("/p/report.R"), None));
        // After a lone `-` the code comes on its input, and the words are its arguments,
        // whatever they look like: not a script it runs, nor code of its own.
        for cmd in ["python3 -I - scripts/estado.R <<'EOF'\nimport sys\nEOF", "python3 - -c x fit.py <<'EOF'\nimport sys\nEOF"] {
            let got = p(cmd);
            assert_eq!((got.len(), got[0].file.as_deref(), got[0].code.as_deref()), (1, None, Some("import sys\n")), "{cmd}");
        }
        assert_eq!(p("Rscript - data/a.R <<'EOF'\nunlink('x')\nEOF")[0].code.as_deref(), Some("unlink('x')\n"));
        assert!(p("cat fit.py | python3 - scripts/estado.R").is_empty(), "code Corral doesn't have");
        for cmd in ["R --vanilla - -e \"unlink('x')\"", "ipython - -c \"unlink('x')\""] {
            assert_eq!(p(cmd)[0].code.as_deref(), Some("unlink('x')"), "{cmd}");
        }
        assert_eq!(p("python3 - one two < fit.py")[0].file.as_deref(), Some("/p/fit.py"));
        let dir = std::env::temp_dir().join(format!("corral-planned-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("report.R"), "pw <- Sys.getenv('DB_PASSWORD')\n").unwrap();
        let got = planned("cat >> report.R <<'EOF'\ncat('done')\nEOF\nRscript report.R", Some(&dir));
        assert_eq!(got[0].code.as_deref(), Some("pw <- Sys.getenv('DB_PASSWORD')\ncat('done')\n"));
        let got = planned("cat>new.R<<'EOF'\nunlink('x')\nEOF\nRscript new.R", Some(&dir));
        assert_eq!(got[0].code.as_deref(), Some("unlink('x')\n"));
        assert!(spaced_operators("Rscript a.R 2>&1 >log").contains("2>&1"), "2>&1 stays whole");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn shell(cmd: &str) -> Found {
        found(&Call { id: "x".into(), shell: Some(cmd.into()), ..Call::default() })
    }

    #[test]
    fn commands_that_run_analysis_or_open_data_are_found_in_their_common_forms() {
        let cases: &[(&str, &[&str], &[&str])] = &[
            ("/usr/bin/python3 -c \"print(1)\"", &["python3"], &[]),
            ("env python3 -c \"print(1)\"", &["python3"], &[]),
            ("timeout 5 Rscript analysis.R", &["Rscript"], &[]),
            ("FOO=1 nice -n 5 .venv/bin/python a.py", &["python"], &[]),
            ("bash -c 'head data/patients.csv'", &[], &["data/patients.csv"]),
            ("cd proj && sh -lc \"Rscript -e 'summary(1)'\"", &["Rscript"], &[]),
            ("corral context --json; head -5 data/patients.csv", &[], &["data/patients.csv"]),
            ("uv run --with pandas python clean.py", &["uv run python"], &[]),
            ("echo $(python3 -c 'print(2)')", &["python3"], &[]),
            ("(cd data && head -3 visits.csv.gz)", &[], &["visits.csv.gz"]),
            ("cat data/*.parquet | wc -l", &[], &["data/*.parquet"]),
            ("./scripts/clean.R --fast", &["clean.R"], &[]),
            ("duckdb -c \"select count(*) from 'data/x.csv'\"", &["duckdb"], &[]),
            ("grep -c yes data/x.csv", &[], &["data/x.csv"]),
            ("awk -F, '{print $1}' data/x.csv | sort | uniq -c", &[], &["data/x.csv"]),
            ("sed -n 1,5p data/x.tsv", &[], &["data/x.tsv"]),
            ("grep -e age -e sex data/x.csv", &[], &["data/x.csv"]),
            ("python3 -c 'print(1 << 2)'\nhead data/p.csv", &["python3"], &["data/p.csv"]),
            ("head < data/p.csv", &[], &["data/p.csv"]),
            ("grep < data/p.csv pattern", &[], &["data/p.csv"]),
            ("grep -e age -v data/x.csv", &[], &["data/x.csv"]),
            ("grep -l age data/x.csv", &[], &["data/x.csv"]),
            ("grep -A2 age data/x.csv", &[], &["data/x.csv"]),
            ("grep -ie age data/x.csv", &[], &["data/x.csv"]),
            ("awk -F, -v n=2 '{print $n}' data/x.csv", &[], &["data/x.csv"]),
            ("jq --arg k v '.[$k]' data/x.ndjson", &[], &["data/x.ndjson"]),
            ("cat <<END-TEXT\nhello\nEND-TEXT\nhead data/p.csv", &[], &["data/p.csv"]),
            ("cat <<'END TEXT' > notes.md\nhead data/q.csv\nEND TEXT\nhead data/p.csv", &[], &["data/p.csv"]),
            ("uv run --with pandas script.py", &["uv run script.py"], &[]),
            ("conda run -n env Rscript a.R", &["conda run Rscript"], &[]),
        ];
        for (cmd, runs, reads) in cases {
            let f = shell(cmd);
            assert_eq!(f.runs, runs.iter().map(|s| s.to_string()).collect::<Vec<_>>(), "{cmd}");
            assert_eq!(f.reads, reads.iter().map(|s| s.to_string()).collect::<Vec<_>>(), "{cmd}");
        }
    }

    #[test]
    fn corral_setup_and_looking_around_are_not_found() {
        for cmd in [
            "env CORRAL_X=1 corral eval x",
            "corral run scripts/a.R 2026 > logs/a.log 2>&1",
            "corral run --lang python -e 'import pandas as pd; print(pd.read_csv(\"data/p.csv\"))'",
            "corral eval 'a <- 1; head(read.csv(\"data/x.csv\"))'",
            "corral eval --why \"x\" <<'EOF'\nread.csv(\"data/p.csv\")\nhead(d)\nEOF",
            "corral eval --lang python <<EOF\nimport pandas as pd\nprint(pd.read_csv('data/p.csv').head())\nEOF\nls data",
            "wc -l data/*.csv", "ls data", "git status && git diff", "python3 --version", "python -m pip install pandas",
            "uv run pytest", "R CMD check .", "head -5 R/clean.R", "cat package.json", "grep -n pattern notes.txt",
            "echo 'Rscript a.R; head data/x.csv'",
            "grep -n 'sas7bdat\\|\"xlsx\"\\|\\.xlsx' rs/src/*.rs", "rg -l '\\.csv$' R/", "grep data.csv notes.md",
            "grep -e data.csv notes.md", "grep -A 2 data.csv notes.md",
            "uv run python -m pip install pandas", "uv run python --version", "uv run which python", "uv run pytest",
            "awk -v f=x.csv '{print}' notes.md", "rm -rf build", "cp a.R b.R", "ls > /dev/null 2>&1", "sqlite3 -version", "sqlite3 -help",
        ] {
            let f = shell(cmd);
            assert!(f.is_empty() && f.scripts.is_empty(), "{cmd}: {f:?}");
        }
    }

    #[test]
    fn data_files_are_known_by_their_extension() {
        for p in ["data/a.csv", "A.TSV", "x.parquet", "s.sas7bdat", "t.xlsx", "c.csv.gz", "*.dta", "r.rds", "db.duckdb"] {
            assert!(is_data(p), "{p}");
        }
        for p in ["a.json", "notes.txt", "clean.R", ".csv", "data/", "Makefile", "x.jsonl"] {
            assert!(!is_data(p), "{p}");
        }
    }

    fn shell_in(cmd: &str, cwd: Option<&str>) -> Found {
        found(&Call { id: "x".into(), shell: Some(cmd.into()), cwd: cwd.map(String::from), ..Call::default() })
    }

    #[test]
    fn script_files_are_found_where_they_ran() {
        let home = env::home().display().to_string();
        let cases: &[(&str, Option<&str>, &[&str])] = &[
            ("Rscript analysis.R", Some("/p"), &["/p/analysis.R"]),
            ("timeout 60 Rscript --vanilla analysis.R arg", Some("/p"), &["/p/analysis.R"]),
            ("cd sub && Rscript -e 'x <- 1' && Rscript a.R > out.log 2>&1", Some("/p"), &["/p/sub/a.R"]),
            ("S=/tmp/s; python3 $S/fit.py", Some("/p"), &["/tmp/s/fit.py"]),
            ("export D=/w; cd ${D}/x && uv run --with pandas python -u clean.py --fast", Some("/p"), &["/w/x/clean.py"]),
            ("uv run fit.py", Some("/p"), &["/p/fit.py"]),
            ("./scripts/clean.R --fast", Some("/p"), &["/p/scripts/clean.R"]),
            ("cd ../q && python ../p/./a.py", Some("/p/r"), &["/p/p/a.py"]),
            ("R --vanilla < model.R", Some("/p"), &["/p/model.R"]),
            ("R -f model.R", Some("/p"), &["/p/model.R"]),
            ("psql -d db -f q.sql", Some("/p"), &["/p/q.sql"]),
            ("sqlite3 x.db < q.sql", Some("/p"), &["/p/q.sql"]),
            ("python3 ~/tools/a.py", Some("/p"), &[&format!("{home}/tools/a.py")]),
            ("Rscript a.R", None, &["a.R"]),
            ("cd - && Rscript a.R", Some("/p"), &["a.R"]),
            ("python -m pytest tests/t.py", Some("/p"), &[]),
            ("python -c 'print(1)' a.py", Some("/p"), &[]),
            ("Rscript -e 'source(\"a.R\")'", Some("/p"), &[]),
            ("python3 - <<'EOF'\nprint(1)\nEOF", Some("/p"), &[]),
            ("cat fit.py | python3 - a.py", Some("/p"), &[]),
            ("sqlite3 x.db 'select 1'", Some("/p"), &[]),
            ("python3 --version", Some("/p"), &[]),
        ];
        for (cmd, cwd, scripts) in cases {
            assert_eq!(shell_in(cmd, *cwd).scripts, scripts.iter().map(|s| s.to_string()).collect::<Vec<_>>(), "{cmd}");
        }
    }

    #[test]
    fn a_subshell_s_cd_stays_in_it() {
        let cases: &[(&str, &[&str])] = &[
            ("sh -c 'cd sub'; python fit.py", &["/p/fit.py"]),
            ("bash -lc 'cd sub && Rscript a.R'; Rscript b.R", &["/p/sub/a.R", "/p/b.R"]),
            ("(cd sub && Rscript a.R); python fit.py", &["/p/sub/a.R", "/p/fit.py"]),
            ("(cd one); (Rscript a.R)", &["/p/a.R"]),
            ("cd sub; (cd deeper; Rscript a.R); Rscript b.R", &["/p/sub/deeper/a.R", "/p/sub/b.R"]),
            ("echo $(cd sub; pwd); Rscript a.R", &["/p/a.R"]),
        ];
        for (cmd, scripts) in cases {
            assert_eq!(shell_in(cmd, Some("/p")).scripts, scripts.iter().map(|s| s.to_string()).collect::<Vec<_>>(), "{cmd}");
        }
    }

    #[test]
    fn what_ran_each_script_and_a_script_written_over_after_it_ran() {
        let f = shell_in("Rscript a.R; uv run python b.py; psql -f c.sql -f d.sql", Some("/p"));
        assert_eq!(f.scripts, ["/p/a.R", "/p/b.py", "/p/c.sql", "/p/d.sql"]);
        assert_eq!(f.script_with, ["Rscript", "uv run python", "psql", "psql"]);
        // Written over after it ran, in the same call; written before it ran isn't.
        assert_eq!(shell_in("python fit.py; cp revised.py fit.py", Some("/p")).rewritten, ["/p/fit.py"]);
        assert!(shell_in("cp revised.py fit.py && python fit.py", Some("/p")).rewritten.is_empty());
        assert!(shell_in("python fit.py > fit.log", Some("/p")).rewritten.is_empty());
        // Replaced by a file of another extension, or moved away; copied into a folder that
        // is there, whatever its name, it isn't.
        assert_eq!(shell_in("python fit.py; mv replacement.tmp fit.py", Some("/p")).rewritten, ["/p/fit.py"]);
        assert_eq!(shell_in("python fit.py; mv fit.py old/", Some("/p")).rewritten, ["/p/fit.py"]);
        let d = std::env::temp_dir().join(format!("corral-outside-{}", std::process::id()));
        std::fs::create_dir_all(d.join("out.v2")).unwrap();
        let f = shell_in("python fit.py; cp fit.py out.v2", d.to_str());
        let into = d.join("out.v2/fit.py").display().to_string();
        std::fs::remove_dir_all(&d).unwrap();
        assert!(f.rewritten.is_empty() && f.touched == [into], "{:?}", f.touched);
    }

    #[test]
    fn a_variable_set_before_is_put_in_and_others_stay() {
        let vars = vec![("S".to_string(), "/tmp/s".to_string()), ("SS".to_string(), "/x".to_string())];
        assert_eq!(expand("$S/a.R", &vars), "/tmp/s/a.R");
        assert_eq!(expand("${S}x/a.R", &vars), "/tmp/sx/a.R");
        assert_eq!(expand("$SS/a.R", &vars), "/x/a.R");
        assert_eq!(expand("$SA/a.R", &vars), "$SA/a.R", "another variable");
        assert_eq!(expand("$HOME/a.R", &vars), "$HOME/a.R");
    }

    #[test]
    fn sql_clients_run_queries_outside_corral() {
        for (cmd, runs) in [("psql -d db -c 'select 1'", &["psql"][..]), ("bq query --use_legacy_sql=false 'select 1'", &["bq"]),
                            ("sqlite3 x.db 'select count(*) from t'", &["sqlite3"]), ("mysql -e 'show tables' db", &["mysql"]),
                            ("psql --version", &[]), ("mysql -V", &[])] {
            assert_eq!(shell(cmd).runs, runs.iter().map(|s| s.to_string()).collect::<Vec<_>>(), "{cmd}");
        }
    }

    #[test]
    fn data_files_written_or_deleted_in_the_shell_are_found() {
        let cases: &[(&str, &[&str], &[&str])] = &[
            ("cat notes.md > results.csv", &["results.csv"], &[]),
            ("head -3 notes.md >> out.tsv", &["out.tsv"], &[]),
            ("cat <<'EOF' > data/new.csv\na,b\nEOF", &["data/new.csv"], &[]),
            ("python3 fit.py > results/pred.csv 2>&1", &["results/pred.csv"], &[]),
            ("rm -f data/old.csv notes.md", &[], &["data/old.csv"]),
            ("mv data/a.csv data/b.csv", &["data/b.csv"], &["data/a.csv"]),
            ("mv data/a.csv archive", &["archive/a.csv"], &["data/a.csv"]),
            ("cp -n results/eq_*.csv results/prev/", &["results/prev/eq_*.csv"], &[]),
            ("cp -t backup data/a.parquet data/b.parquet", &["backup/a.parquet", "backup/b.parquet"], &[]),
            ("sed -i 's/a/b/' data/x.csv", &["data/x.csv"], &[]),
            ("echo 1,2 | tee -a data/log.csv", &["data/log.csv"], &[]),
            ("truncate -s 0 data/x.csv", &["data/x.csv"], &[]),
            ("unlink w.xlsx", &[], &["w.xlsx"]),
            ("OUT=results.csv; echo 1 > \"$OUT\"", &["results.csv"], &[]),
            // One whose variable isn't known stays out.
            ("D=data; rm $D/old.csv $X.csv", &[], &["data/old.csv"]),
            ("shred data/a.csv", &["data/a.csv"], &[]),
            ("shred -u data/a.csv", &["data/a.csv"], &["data/a.csv"]),
            ("cp -t backup.csv data/a.csv", &["backup.csv/a.csv"], &[]),
            ("OUT=results.csv; cp input.csv \"$OUT\"", &["results.csv"], &[]),
            ("cp data/a.csv backup", &["backup/a.csv"], &[]),
            ("cp data/a.csv data/b.csv out", &["out/a.csv", "out/b.csv"], &[]),
        ];
        for (cmd, writes, removes) in cases {
            let f = shell(cmd);
            assert_eq!(f.writes, writes.iter().map(|s| s.to_string()).collect::<Vec<_>>(), "{cmd}");
            assert_eq!(f.removes, removes.iter().map(|s| s.to_string()).collect::<Vec<_>>(), "{cmd}");
        }
        // Every file it writes, data or not, where it ran: to tell a script changed after.
        assert_eq!(shell_in("cd R && sed -i 's/a/b/' clean.R", Some("/p")).touched, ["/p/R/clean.R"]);
    }

    #[test]
    fn what_the_agents_own_tools_wrote_or_deleted_is_found() {
        let claude = |name: &str, input: &str| format!(r#"{{"type":"assistant","cwd":"/p","message":{{"content":[{{"type":"tool_use","id":"t","name":"{name}","input":{input}}}]}}}}"#);
        let one = |line: String| {
            let c = calls_in(&crate::json::parse(&line).unwrap());
            assert_eq!(c.len(), 1, "{line}");
            let f = found(&c[0]);
            (c[0].clone(), f)
        };
        let (c, f) = one(claude("Write", r#"{"file_path":"/p/data/made.csv","content":"a,b\n1,2\n"}"#));
        assert_eq!((c.writes, f.writes), (vec!["/p/data/made.csv".to_string()], vec!["/p/data/made.csv".to_string()]));
        let (_, f) = one(claude("Edit", r#"{"file_path":"/p/R/clean.R","old_string":"a","new_string":"b"}"#));
        assert!(f.writes.is_empty() && f.is_empty() && f.touched == ["/p/R/clean.R"], "{f:?}");
        let (_, f) = one(claude("NotebookEdit", r#"{"notebook_path":"/p/a.ipynb","new_source":"x"}"#));
        assert_eq!(f.touched, ["/p/a.ipynb"]);
        // Claude Code's shell, in the folder its entry names.
        let (c, f) = one(claude("Bash", r#"{"command":"Rscript fit.R"}"#));
        assert_eq!((c.cwd.as_deref(), f.scripts), (Some("/p"), vec!["/p/fit.R".to_string()]));
        // Gemini CLI's.
        let gemini = r#"{"type":"gemini","toolCalls":[{"id":"g1","name":"write_file","args":{"file_path":"out/t.xlsx","content":"x"}},
                        {"id":"g2","name":"replace","args":{"file_path":"data/a.csv","old_string":"1","new_string":"2"}},
                        {"id":"g3","name":"run_shell_command","args":{"command":"Rscript a.R","dir_path":"sub"}}]}"#;
        let c = calls_in(&crate::json::parse(gemini).unwrap());
        assert_eq!(c.iter().map(|c| found(c).writes).collect::<Vec<_>>(), [vec!["out/t.xlsx".to_string()], vec!["data/a.csv".to_string()], vec![]]);
        assert_eq!(c[2].cwd.as_deref(), Some("sub"));
        // Codex's patch, as its own tool and in its shell.
        let patch = "*** Begin Patch\n*** Add File: data/new.csv\n+a,b\n*** Update File: R/a.R\n@@\n-x\n+y\n*** Delete File: data/old.parquet\n*** End Patch";
        let codex = format!(r#"{{"type":"response_item","payload":{{"type":"custom_tool_call","call_id":"x1","name":"apply_patch","input":"{patch}"}}}}"#);
        let c = calls_in(&crate::json::parse(&codex).unwrap());
        let f = found(&c[0]);
        assert_eq!((f.writes, f.removes), (vec!["data/new.csv".to_string()], vec!["data/old.parquet".to_string()]));
        let moved = "*** Begin Patch\\n*** Update File: data/old.csv\\n*** Move to: data/new.csv\\n@@\\n-a\\n+b\\n*** End Patch";
        let codex_move = format!(r#"{{"type":"response_item","payload":{{"type":"custom_tool_call","call_id":"x3","name":"apply_patch","input":"{moved}"}}}}"#);
        let f = found(&calls_in(&crate::json::parse(&codex_move).unwrap())[0]);
        assert_eq!((f.writes, f.removes), (vec!["data/new.csv".to_string()], vec!["data/old.csv".to_string()]));
        let shell_patch = format!(r#"{{"type":"response_item","payload":{{"type":"function_call","call_id":"x2","name":"shell","arguments":"{{\"command\":[\"apply_patch\",\"{}\"],\"workdir\":\"/q\"}}"}}}}"#,
                                  patch.replace('\\', "\\\\"));
        let c = calls_in(&crate::json::parse(&shell_patch).unwrap());
        assert_eq!(c[0].cwd.as_deref(), Some("/q"));
        let f = found(&c[0]);
        assert!(f.touched.contains(&"/q/R/a.R".to_string()), "{f:?}");
        assert_eq!((f.writes, f.removes), (vec!["data/new.csv".to_string()], vec!["data/old.parquet".to_string()]));
        // opencode's, as Corral's plugin passes them.
        let c = plugin_call(&crate::json::parse(r#"{"id":"o1","tool":"write","args":{"filePath":"data/b.csv"}}"#).unwrap()).unwrap();
        assert_eq!(found(&c).writes, ["data/b.csv"]);
        let c = plugin_call(&crate::json::parse(r#"{"id":"o2","tool":"bash","args":{"command":"Rscript a.R","workdir":"/w"}}"#).unwrap()).unwrap();
        assert_eq!(found(&c).scripts, ["/w/a.R"]);
    }

    #[test]
    fn a_script_too_large_to_keep_or_whose_folder_isn_t_known_has_no_copy() {
        let dir = std::env::temp_dir().join(format!("corral-kept-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let big = dir.join("big.R");
        let body = vec![b'#'; KEPT_MOST as usize + 10];
        std::fs::write(&big, &body).unwrap();
        let (v, kept) = kept_script(&big, Some(&dir));
        assert!(!kept);
        assert_eq!(v.to_json(), format!(r#"{{"path":"big.R","sha256":"{}","bytes":{},"kept":false}}"#,
                                        crate::sha256::sha256_hex(&body), body.len()));
        assert!(kept_copy(&v).is_none());
        // Relative: not looked for where this process happens to be (the tests run in rs/,
        // which has a Cargo.toml).
        assert!(Path::new("Cargo.toml").is_file());
        let (v, kept) = kept_script(Path::new("Cargo.toml"), None);
        assert!(!kept && v.get("missing") == &Value::Bool(true), "{}", v.to_json());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn writing_files_alone_says_nothing_to_the_user() {
        let wrote = obj(vec![("writes", Value::Arr(vec!["data/a.csv".into()]))]);
        assert!(line_for_user(&[wrote]).is_none());
    }

    fn calls(lines: &[&str]) -> Vec<Call> {
        after_last_request(&(lines.join("\n") + "\n")).0
    }

    #[test]
    fn a_read_cut_at_its_most_keeps_a_line_that_starts_there() {
        let dir = std::env::temp_dir().join(format!("corral-lines-from-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let tail = 400;
        // The cut falls where a line starts: that line is read.
        let at_start = dir.join("start.jsonl");
        std::fs::write(&at_start, format!("first\n{}\n", "x".repeat(tail - 1))).unwrap();
        let (text, end) = lines_from(&at_start, 0, tail as u64);
        assert!(text.len() == tail && text.starts_with('x'), "{}", text.len());
        assert_eq!(end, 6 + tail as u64);
        // The cut falls inside a line: the read starts at the next one.
        let inside = dir.join("inside.jsonl");
        std::fs::write(&inside, format!("first\n{}\n{}\n", "y".repeat(10), "x".repeat(tail - 6))).unwrap();
        let (text, _) = lines_from(&inside, 0, tail as u64);
        assert!(text.starts_with('x') && text.len() == tail - 5, "{}", text.len());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_first_read_goes_back_in_steps_to_the_user_s_message() {
        let dir = crate::testdir::Gone::empty(std::env::temp_dir().join(format!("corral-first-read-{}", std::process::id())));
        let path = dir.0.join("t.jsonl");
        let asked = r#"{"type":"user","message":{"role":"user","content":"Share of adults?"}}"#;
        let call = |id: &str| format!(r#"{{"type":"assistant","message":{{"content":[{{"type":"tool_use","id":"{id}","name":"Bash","input":{{"command":"head data/p.csv"}}}}]}}}}"#);
        let plot = format!(r#"{{"type":"user","message":{{"role":"user","content":[{{"type":"tool_result","tool_use_id":"t1","content":"{}"}}]}}}}"#, "x".repeat(600));
        let text = format!("{asked}\n{}\n{plot}\n{}\n", call("t1"), call("t2"));
        std::fs::write(&path, &text).unwrap();
        // The first step holds only the end of the turn; the next one, the user's message.
        let (calls, from, end) = first_read(&path, &[400, 1600, 6400]);
        assert_eq!(calls.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["t1", "t2"]);
        assert_eq!((from, end), (0, text.len() as u64));
        // Past the last step, the calls read so far, from where that read starts.
        let (calls, from, _) = first_read(&path, &[400]);
        assert_eq!(calls.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["t2"]);
        assert_eq!(from, (text.len() - call("t2").len() - 1) as u64);
    }

    #[test]
    fn a_turn_s_calls_come_after_the_user_s_last_message_in_each_agent_s_transcript() {
        // Claude Code: tool results come back as user lines, which aren't the user's words.
        let claude = calls(&[
            r#"{"type":"user","message":{"role":"user","content":"Earlier question"}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t0","name":"Bash","input":{"command":"head data/old.csv"}}]}}"#,
            r#"{"type":"user","message":{"role":"user","content":"Share of adults?"}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Looking"},{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"head -5 data/p.csv"}}]}}"#,
            r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","content":"age,htn"}]}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t2","name":"Read","input":{"file_path":"/p/data/p.csv"}},{"type":"tool_use","id":"t3","name":"Grep","input":{"pattern":"x","glob":"*.csv"}}]}}"#,
        ]);
        assert_eq!(claude.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["t1", "t2", "t3"]);
        assert_eq!(found(&claude[1]).reads, ["/p/data/p.csv"]);
        assert_eq!(found(&claude[2]).reads, ["*.csv"]);
        // Codex: exec_command's cmd, and the older shell's words.
        let codex = calls(&[
            r#"{"timestamp":"t","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"Compare the years"}]}}"#,
            r#"{"timestamp":"t","type":"response_item","payload":{"type":"function_call","name":"exec_command","arguments":"{\"cmd\":\"Rscript -e 'mean(1)'\"}","call_id":"c1"}}"#,
            r#"{"timestamp":"t","type":"response_item","payload":{"type":"function_call","name":"shell","arguments":"{\"command\":[\"bash\",\"-lc\",\"cat data/y.csv\"]}","call_id":"c2"}}"#,
            r#"{"timestamp":"t","type":"response_item","payload":{"type":"local_shell_call","call_id":"c3","status":"completed","action":{"type":"exec","command":["python3","a.py"]}}}"#,
        ]);
        assert_eq!(codex.iter().map(|c| (c.id.as_str(), c.shell.as_deref().unwrap_or(""))).collect::<Vec<_>>(),
                   [("c1", "Rscript -e 'mean(1)'"), ("c2", "cat data/y.csv"), ("c3", "python3 a.py")]);
        // Gemini CLI: toolCalls on its messages.
        let gemini = calls(&[
            r#"{"id":"1","type":"user","content":[{"text":"Which ward?"}]}"#,
            r#"{"id":"2","type":"gemini","content":"","toolCalls":[{"id":"g1","name":"run_shell_command","args":{"command":"python3 -c 'print(1)'"}},{"id":"g2","name":"read_file","args":{"file_path":"data/stays.csv"}}]}"#,
        ]);
        assert_eq!(gemini.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["g1", "g2"]);
        // Corral's own review, sent back as a message, isn't the user's: the turn goes on.
        let reviewed = calls(&[
            r#"{"type":"user","message":{"role":"user","content":"Share of adults?"}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"head data/p.csv"}}]}}"#,
            r#"{"type":"user","message":{"role":"user","content":"[corral] Corral reviewed this turn"}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t2","name":"Bash","input":{"command":"cat data/p.csv"}}]}}"#,
        ]);
        assert_eq!(reviewed.len(), 2);
    }

    #[test]
    fn calls_before_the_user_s_last_message_came_in_an_interrupted_turn() {
        let entries = |lines: &[&str]| lines.iter().filter_map(|l| crate::json::parse(l).ok()).collect::<Vec<_>>();
        let read = since_cursor(entries(&[
            r#"{"type":"user","message":{"role":"user","content":"Second question"}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t2","name":"Bash","input":{"command":"Rscript -e 1"}}]}}"#,
            r#"{"type":"user","message":{"role":"user","content":[{"type":"text","text":"[Request interrupted by user for tool use]"}]}}"#,
            r#"{"type":"user","message":{"role":"user","content":"Third question"}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t3","name":"Bash","input":{"command":"head data/b.csv"}}]}}"#,
        ]));
        assert_eq!(read.iter().map(|c| (c.id.as_str(), c.earlier)).collect::<Vec<_>>(), [("t2", true), ("t3", false)]);
        // The turn the agent goes on with after Corral's review: no new message of the user's.
        let read = since_cursor(entries(&[
            r#"{"type":"user","message":{"role":"user","content":"[corral] Corral reviewed this turn"}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t4","name":"Bash","input":{"command":"head data/b.csv"}}]}}"#,
        ]));
        assert!(read.len() == 1 && !read[0].earlier);
    }

    #[test]
    fn opencode_s_calls_come_from_corral_s_plugin() {
        let input = crate::json::parse(r#"{"tool_calls":[{"id":"o1","tool":"bash","args":{"command":"head data/a.csv"}},
            {"id":"o2","tool":"read","args":{"filePath":"/p/data/a.parquet"}},{"id":"o3","tool":"glob","args":{"pattern":"*.csv"}},
            {"id":"o4","tool":"edit","args":{"filePath":"data/a.csv"}}]}"#).unwrap();
        let (c, moved) = turn_calls(&input, &Value::Null);
        assert!(moved.is_empty());
        assert_eq!(c.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["o1", "o2", "o4"]);
        assert_eq!(found(&c[2]).writes, ["data/a.csv"]);
        assert_eq!(found(&c[1]).reads, ["/p/data/a.parquet"]);
    }

    #[test]
    fn a_batch_of_unread_calls_is_known_by_its_name() {
        let log = r#"{"decision":"outside","lang":"shell","agent_pane":"w1:p2","call":"dropped:s1:c2","unread":3}"#;
        assert!(recorded_ids(log, "w1:p2").contains("dropped:s1:c2"));
    }

    #[test]
    fn a_call_already_recorded_for_the_pane_is_known() {
        let log = concat!(
            r#"{"decision":"outside","lang":"shell","agent_pane":"w1:p2","call":"t1","code":"head data/p.csv"}"#, "\n",
            r#"{"decision":"outside","lang":"shell","agent_pane":"w9:p9","call":"t2","code":"head data/p.csv"}"#, "\n",
            r#"{"decision":"ran","lang":"r","agent_pane":"w1:p2","code":"x"}"#, "\n");
        assert_eq!(recorded_ids(log, "w1:p2"), HashSet::from(["t1".to_string()]));
        // A command the gate stopped didn't run; one the user let through did.
        let gated = r#"{"decision":"refused","lang":"gate","agent_pane":"w1:p2","call":"g1","code":"Rscript a.R"}
{"decision":"approved","lang":"gate","agent_pane":"w1:p2","call":"g2","code":"Rscript b.R"}"#;
        assert_eq!(recorded_ids(gated, "w1:p2"), HashSet::from(["g1".to_string()]));
    }

    #[test]
    fn the_user_hears_what_reached_the_model_in_a_sensitive_project() {
        assert!(line_for_user(&[]).is_none());
        let e = |j: &str| crate::json::parse(j).unwrap();
        let said = line_for_user(&[e(r#"{"runs":["Rscript"]}"#), e(r#"{"reads":["data/a.csv"]}"#), e(r#"{"reads":["data/b.csv"]}"#)]).unwrap();
        let line = said.get("systemMessage").str().unwrap();
        assert!(line.starts_with("! "), "{line}");
        assert!(line.contains(tr("1 command(s)", "1 comando(s)")) && line.contains("data/a.csv, data/b.csv"), "{line}");
    }
}

