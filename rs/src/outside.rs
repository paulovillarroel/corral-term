//! What an agent did outside Corral in a turn: the shell commands of its own that ran R,
//! Python or DuckDB, and the data files it opened itself (cat, head… in its shell, or its
//! own read tool). Corral's consoles record what goes through `corral eval`; this is the
//! rest, which the audit log otherwise never sees: analysis no one can trace, and, in a
//! sensitive project, values that reached the model without Corral's output rules.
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
//! in a pipeline, or inside `sh -c`, and a data file by its extension. A command built
//! from a variable, a file read by a script of the agent's own, and the subagents of
//! Codex and Gemini CLI escape it.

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

/// A tool call of the agent's: a shell command, or what its own read or search tool opened;
/// whether it came in a turn before the one that just ended (one the user interrupted),
/// and the subagent that made it.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Call {
    pub id: String,
    pub shell: Option<String>,
    pub paths: Vec<String>,
    pub earlier: bool,
    pub subagent: Option<String>,
}

/// What a call did outside Corral: the programs it ran analysis with, and the data files
/// it opened.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Found {
    pub runs: Vec<String>,
    pub reads: Vec<String>,
}

impl Found {
    fn is_empty(&self) -> bool {
        self.runs.is_empty() && self.reads.is_empty()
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
    let strs = |vs: &[&Value]| vs.iter().filter_map(|v| v.str()).map(String::from).collect::<Vec<_>>();
    if e.get("type").str() == Some("assistant") {
        for c in e.get("message").get("content").arr().iter().filter(|c| c.get("type").str() == Some("tool_use")) {
            let i = c.get("input");
            out.extend(match c.get("name").str() {
                Some("Bash") => call(c.get("id"), i.get("command").str().map(String::from), Vec::new()),
                Some("Read") => call(c.get("id"), None, strs(&[i.get("file_path")])),
                Some("Grep") => call(c.get("id"), None, strs(&[i.get("path"), i.get("glob")])),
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
                let command = match p.get("name").str() {
                    Some("exec_command") => args.get("cmd").str().map(String::from),
                    Some("shell_command") => args.get("command").str().map(String::from),
                    // Earlier versions': the command as the words it runs, ["bash", "-lc", "…"].
                    Some("shell" | "container.exec") => argv_command(args.get("command")),
                    _ => None,
                };
                out.extend(command.and_then(|c| call(id, Some(c), Vec::new())));
            }
            Some("local_shell_call") => out.extend(argv_command(p.get("action").get("command")).and_then(|c| call(id, Some(c), Vec::new()))),
            _ => {}
        }
    }
    for c in e.get("toolCalls").arr() {
        let a = c.get("args");
        out.extend(match c.get("name").str() {
            Some("run_shell_command") => call(c.get("id"), a.get("command").str().map(String::from), Vec::new()),
            Some("read_file") => call(c.get("id"), None, strs(&[a.get("file_path")])),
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
        "bash" => Some(Call { id, shell: Some(a.get("command").str()?.to_string()), ..Call::default() }),
        "read" => Some(Call { id, paths: a.get("filePath").str().map(String::from).into_iter().collect(), ..Call::default() }),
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

/// What a call did outside Corral.
pub(crate) fn found(call: &Call) -> Found {
    let mut f = Found::default();
    if let Some(cmd) = &call.shell {
        for words in parts(cmd, 0) {
            if let Some(p) = runs(&words) {
                f.runs.push(p);
            }
            if READERS.contains(&base(&words[0])) {
                f.reads.extend(operands(&words).into_iter().filter(|a| is_data(a)));
            }
        }
    }
    f.reads.extend(call.paths.iter().filter(|p| is_data(p)).cloned());
    f.reads.dedup();
    f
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
fn parts(cmd: &str, depth: usize) -> Vec<Vec<String>> {
    let mut out = Vec::new();
    for part in split(&without_heredocs(cmd)) {
        let words = env::shell_words(&part);
        let w = bare(&words);
        let Some(first) = w.first() else { continue };
        let program = base(first);
        if program == "corral" {
            continue;
        }
        if is_shell(program) {
            let script = w.iter().position(|a| a.starts_with('-') && !a.starts_with("--") && a.ends_with('c')).and_then(|i| w.get(i + 1));
            if let Some(s) = script.filter(|_| depth < SHELL_DEPTH) {
                out.extend(parts(s, depth + 1));
                continue;
            }
        }
        out.push(w.to_vec());
    }
    out
}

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
    let mut out: Vec<&str> = Vec::new();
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
            for body in lines.by_ref() {
                if body.trim() == end {
                    break;
                }
            }
        }
    }
    out.join("\n")
}

/// The text split where one command ends and another starts, outside quotes: ; & | new
/// lines, and the parentheses and backquotes around a subshell or a command's output.
fn split(text: &str) -> Vec<String> {
    let (mut out, mut cur) = (Vec::new(), String::new());
    let (mut single, mut double, mut escaped) = (false, false, false);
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
                out.push(std::mem::take(&mut cur));
            }
            _ => cur.push(c),
        }
    }
    out.push(cur);
    out.into_iter().map(|p| p.trim().trim_end_matches('$').trim().to_string()).filter(|p| !p.is_empty()).collect()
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

/// The program a command ran analysis with, if it did: R, Python or DuckDB, or a script of
/// theirs, directly or through `uv run` and the like. Not installing packages, making an
/// environment, asking a version or building an R package.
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
    if !is_interpreter(program) {
        return None;
    }
    let rest: Vec<&str> = words[1..].iter().map(String::as_str).collect();
    let setup = match rest.as_slice() {
        [] => false,
        ["CMD", ..] if program == "R" => true,
        ["--version" | "-V" | "--help" | "-h"] => true,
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
    log.lines().filter(|l| l.contains(r#""decision":"outside""#))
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
    let calls: Vec<(Call, Found)> = calls.into_iter()
        .filter(|c| !seen.contains(&c.id))
        .map(|c| { let f = found(&c); (c, f) })
        .filter(|(_, f)| !f.is_empty())
        .collect();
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
    for (call, f) in calls {
        if !done.insert(call.id.clone()) {
            continue;
        }
        let list = |v: &[String]| Value::Arr(v.iter().map(|s| Value::from(s.as_str())).collect());
        let mut e = entry(if call.shell.is_some() { "shell" } else { "read" }, &call.id,
                          call.shell.clone().unwrap_or_else(|| call.paths.join(", ")));
        if !f.runs.is_empty() {
            e.set("runs", list(&f.runs));
        }
        if !f.reads.is_empty() {
            e.set("reads", list(&f.reads));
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

/// The line for the user at the end of a turn in a sensitive project, when the agent did
/// something outside Corral: whatever those calls returned went to the model without
/// Corral's rules. Corral reads the calls the agent made, not whether each one worked.
pub(crate) fn line_for_user(entries: &[Value]) -> Option<Value> {
    if entries.is_empty() {
        return None;
    }
    let runs = entries.iter().filter(|e| !e.get("runs").arr().is_empty()).count();
    let mut files: Vec<&str> = entries.iter().flat_map(|e| e.get("reads").arr().iter().filter_map(Value::str)).collect();
    files.dedup();
    let mut did = Vec::new();
    if runs > 0 {
        did.push(trf!("ran {runs} command(s) with R, Python or DuckDB outside Corral", "corrió {runs} comando(s) con R, Python o DuckDB fuera de Corral"));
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
            "corral eval 'a <- 1; head(read.csv(\"data/x.csv\"))'",
            "corral eval --why \"x\" <<'EOF'\nread.csv(\"data/p.csv\")\nhead(d)\nEOF",
            "corral eval --lang python <<EOF\nimport pandas as pd\nprint(pd.read_csv('data/p.csv').head())\nEOF\nls data",
            "wc -l data/*.csv", "ls data", "git status && git diff", "python3 --version", "python -m pip install pandas",
            "uv run pytest", "R CMD check .", "head -5 R/clean.R", "cat package.json", "grep -n pattern notes.txt",
            "echo 'Rscript a.R; head data/x.csv'",
            "grep -n 'sas7bdat\\|\"xlsx\"\\|\\.xlsx' rs/src/*.rs", "rg -l '\\.csv$' R/", "grep data.csv notes.md",
            "cat notes.md > results.csv", "head -3 notes.md >> out.tsv", "grep -e data.csv notes.md", "grep -A 2 data.csv notes.md",
            "uv run python -m pip install pandas", "uv run python --version", "uv run which python", "uv run pytest",
            "cat <<'EOF' > data/new.csv\na,b\nEOF", "awk -v f=x.csv '{print}' notes.md",
        ] {
            assert_eq!(shell(cmd), Found::default(), "{cmd}");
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
            {"id":"o2","tool":"read","args":{"filePath":"/p/data/a.parquet"}},{"id":"o3","tool":"edit","args":{}}]}"#).unwrap();
        let (c, moved) = turn_calls(&input, &Value::Null);
        assert!(moved.is_empty());
        assert_eq!(c.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["o1", "o2"]);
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

