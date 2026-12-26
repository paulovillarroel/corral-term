//! DuckDB for Corral's tables: the viewer and Mirador. Starting the DuckDB CLI
//! costs more than most of the queries they make (8 ms against 1 to 5 ms), so each
//! Corral process that needs it keeps one DuckDB open and sends it every query
//! over stdin, one after another. It closes after 30 s without queries, and with
//! the process that owns it (its stdin closes), so nothing stays open at rest.
//!
//! Each query is followed by `SELECT '<mark>'`: everything DuckDB prints before
//! the mark's row is that query's answer. stderr goes to the same pipe, so an
//! error arrives the same way, as text that isn't JSON.

use crate::env;
use crate::i18n::tr;
use crate::json::{self, Value};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How long DuckDB stays open without queries, in milliseconds (30 s; tests shorten it).
static IDLE_MS: AtomicU64 = AtomicU64::new(30_000);

fn idle() -> Duration {
    Duration::from_millis(IDLE_MS.load(Ordering::SeqCst))
}

/// One DuckDB. The tables' is shared (SESSION); a database's is its own (database.rs), so
/// a slow query there never holds up a table.
pub(crate) struct Session {
    child: Child,
    input: ChildStdin,
    output: BufReader<std::io::PipeReader>,
    mark: String,
    n: u64,
    used: Instant,
}

static SESSION: Mutex<Option<Session>> = Mutex::new(None);

/// Held by every test that runs DuckDB: they share SESSION, and
/// one_duckdb_answers_one_query_after_another waits for it to close when idle, which
/// another test's queries at the same time would keep from happening.
#[cfg(test)]
pub(crate) static TESTS: Mutex<()> = Mutex::new(());

impl Session {
    /// `vars`: its environment, on top of this process's; an empty value takes one away.
    pub(crate) fn start(vars: &[(String, String)]) -> Result<Session, String> {
        let (reader, writer) = std::io::pipe().map_err(|e| e.to_string())?;
        let errors = writer.try_clone().map_err(|e| e.to_string())?;
        // DuckDB 2 answers in its agent mode when an agent's variable is set (AI_AGENT,
        // CLAUDECODE, …) and stdout isn't a terminal, and Corral reads plain JSON whoever
        // started it: DUCKDB_AGENT_MODE=0 turns that mode off, whichever agent it was (an
        // older DuckDB ignores it, and rejects 2.0's -no-agent).
        // -init /dev/null skips your ~/.duckdbrc: DuckDB says it loads it on stderr, before
        // the first answer, which then isn't JSON, and its settings (.timer, .mode) change
        // what DuckDB prints. Not -no-init: DuckDB 1.4 and 1.5.0 refuse it and exit, and the
        // one on the PATH may be one of those. Corral's own DuckDB, the version it was tested
        // with, else the one on the PATH (env::tool).
        let mut command = Command::new(env::tool("duckdb"));
        command.args(["-json", "-init", "/dev/null"]).env("DUCKDB_AGENT_MODE", "0");
        for (name, value) in vars {
            if value.is_empty() { command.env_remove(name) } else { command.env(name, value) };
        }
        let mut child = command
            .stdin(Stdio::piped()).stdout(writer).stderr(errors)
            .spawn().map_err(|_| tr("DuckDB isn't installed: corral install brings it", "DuckDB no está instalado: corral install lo trae").to_string())?;
        let input = child.stdin.take().ok_or(tr("DuckDB failed", "DuckDB falló"))?;
        Ok(Session { child, input, output: BufReader::new(reader), mark: format!("corral-end-{}", env::random_hex(6)), n: 0, used: Instant::now() })
    }

    pub(crate) fn pid(&self) -> u32 {
        self.child.id()
    }

    /// The rows of one query, or its error.
    pub(crate) fn rows(&mut self, sql: &str) -> Result<Value, String> {
        answer(&self.ask(sql)?)
    }

    /// What DuckDB printed for `sql`, up to the mark.
    pub(crate) fn ask(&mut self, sql: &str) -> Result<String, String> {
        // The CLI ends a line at a NUL: it would wait for the rest, and Corral for its answer.
        if sql.contains('\0') {
            return Ok(tr("a query can't have a NUL character", "una consulta no puede tener un carácter nulo").into());
        }
        self.n += 1;
        let mark = format!("{}-{}", self.mark, self.n);
        let ended = || tr("DuckDB ended", "DuckDB terminó").to_string();
        write!(self.input, "{sql};\nSELECT '{mark}' AS corral_end;\n").and_then(|_| self.input.flush()).map_err(|_| ended())?;
        let mut text = String::new();
        loop {
            let mut line = String::new();
            if self.output.read_line(&mut line).map_err(|_| ended())? == 0 {
                return Err(ended());
            }
            if line.contains(&mark) {
                break;
            }
            text.push_str(&line);
        }
        self.used = Instant::now();
        Ok(text)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The rows of one query, as JSON. One retry with a new DuckDB when the open one
/// ended (killed, crashed); a query that fails says why, as before.
pub fn query(sql: &str) -> Result<Value, String> {
    let text = {
        let mut slot = SESSION.lock().unwrap_or_else(|e| e.into_inner());
        let first = match slot.as_mut() {
            Some(s) => s.ask(sql),
            None => Err(String::new()),
        };
        match first {
            Ok(t) => t,
            Err(_) => {
                *slot = None;
                let mut s = Session::start(&[])?;
                let t = s.ask(sql)?;
                *slot = Some(s);
                close_when_idle();
                t
            }
        }
    };
    answer(&text)
}

/// What DuckDB printed for one query, read: its rows, or its error. A query without
/// rows prints nothing in DuckDB 1.4, `[]` from 1.5.2 on, and `[{]`, which isn't JSON,
/// in 1.5.0 and 1.5.1; the DuckDB on the PATH may be any of them (env::tool).
fn answer(text: &str) -> Result<Value, String> {
    let t = text.trim();
    if t.is_empty() || t == "[{]" {
        Ok(Value::Arr(Vec::new()))
    } else if t.starts_with('[') {
        // A DOUBLE or FLOAT that is Inf, -Inf or NaN comes as a bare Infinity, -Infinity
        // or NaN, which plain JSON doesn't take: read as numbers, they show as R shows them.
        json::parse_nonfinite(t)
    } else {
        Err(t.to_string())
    }
}

/// A thread that closes DuckDB once it has been idle() without queries, and then
/// ends too: nothing runs while no table is open. Called with SESSION locked.
fn close_when_idle() {
    static WATCHING: AtomicBool = AtomicBool::new(false);
    if WATCHING.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(|| loop {
        std::thread::sleep(idle() / 6);
        let mut slot = SESSION.lock().unwrap_or_else(|e| e.into_inner());
        if slot.as_ref().is_none_or(|s| s.used.elapsed() >= idle()) {
            *slot = None;
            WATCHING.store(false, Ordering::SeqCst);
            return;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Needs the duckdb CLI; without it, there is nothing to check.
    #[test]
    fn one_duckdb_answers_one_query_after_another() {
        if !env::has_tool("duckdb") {
            return;
        }
        let _one = TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let first = |v: Value, k: &str| v.arr().first().map(|r| r.get(k).clone()).unwrap_or(Value::Null);
        // Idle, it closes by itself, and the thread watching it ends.
        IDLE_MS.store(300, Ordering::SeqCst);
        assert_eq!(first(query("SELECT 1 AS one").unwrap(), "one").num(), Some(1.0));
        // Within 6 s: when another test started DuckDB first, the thread watching it still
        // sleeps a sixth of the 30 s it had then.
        let end = Instant::now() + Duration::from_secs(6);
        while SESSION.lock().unwrap().is_some() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(SESSION.lock().unwrap().is_none(), "DuckDB still open after being idle");
        IDLE_MS.store(30_000, Ordering::SeqCst);
        assert_eq!(first(query("SELECT 42 AS x").unwrap(), "x").num(), Some(42.0));
        let pid = SESSION.lock().unwrap().as_ref().map(|s| s.child.id());
        assert!(query("SELECT 1 AS a WHERE false").unwrap().arr().is_empty());
        let err = query("SELECT nope FROM nowhere").unwrap_err();
        assert!(err.contains("nowhere"), "{err}");
        // A string with a semicolon and quotes, then the same DuckDB still answers.
        assert_eq!(first(query("SELECT 'a;''b' AS s").unwrap(), "s").str(), Some("a;'b"));
        assert_eq!(SESSION.lock().unwrap().as_ref().map(|s| s.child.id()), pid);
        // If it dies, the next query starts another one.
        if let Some(s) = SESSION.lock().unwrap().as_mut() {
            let _ = s.child.kill();
            let _ = s.child.wait();
        }
        assert_eq!(first(query("SELECT 7 AS y").unwrap(), "y").num(), Some(7.0));
    }

    /// A query without rows reads as no rows from every DuckDB: nothing (1.4), `[{]`
    /// (1.5.0 and 1.5.1) or `[]` (1.5.2 on), as each prints it. Needs no DuckDB.
    #[test]
    fn no_rows_reads_the_same_from_every_duckdb() {
        for none in ["", "[{]\n", "[]\n"] {
            assert!(answer(none).unwrap().arr().is_empty(), "{none:?}");
        }
        let rows = answer("[{\"a\":1},\n{\"a\":2}]\n").unwrap();
        assert_eq!(rows.arr().iter().map(|r| r.get("a").num()).collect::<Vec<_>>(), [Some(1.0), Some(2.0)]);
        let err = answer("Catalog Error: Table with name nowhere does not exist!\n").unwrap_err();
        assert!(err.starts_with("Catalog Error") && err.ends_with("exist!"), "{err}");
        // A broken answer still says so, rather than reading as no rows.
        assert!(answer("[{\"a\":1}\n").is_err());
    }
}
