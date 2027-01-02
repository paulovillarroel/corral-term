//! What a run asked databases: which server and database, which tables, when and how many
//! rows. The data of an analysis is often a query's, and a run's record had its script and
//! the files it wrote, and nothing of where its data came from.
//!
//! R and Python note it as the script asks (r/verify.R, through DBI; py/corral_queries.py,
//! psycopg and psycopg2), in a folder of the job that only the user reads: each query as it
//! was sent, and the rows the script fetched. Here the folder is read and deleted, and what
//! is kept has no values: a query can carry a patient's number, written in it or pasted by
//! the script. Each text in quotes, each number and each comment goes, and a list of them
//! counts as one, so that the same query with another value is the same. One that can't be
//! read for sure isn't kept as text: that a query was made, and its rows, is.
//!
//! It is what was seen, not all there was: a process of its own that isn't a fork, or a
//! library that asks in another way, isn't here (unseen names some). Nor does it say whether
//! the data changed since: only when it was read, and how much came.

use crate::i18n::{thousands, tr};
use crate::json::Value;
use std::path::Path;

/// Different queries kept for each database, and tables for each query: the rest, counted.
const MOST: usize = 50;
/// A query's text as the log keeps it, in characters; its SHA-256 is of all of it.
const TEXT_MOST: usize = 1000;
/// The lines an agent or a popup gets.
const LINES_MOST: usize = 12;

// ---- a query without its values

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    /// A keyword or a name, as written.
    Word(String),
    /// A name in quotes.
    Name(String),
    /// A text or a number, which isn't kept; a text's, while it is read, for DuckDB's files.
    Value(Option<String>),
    /// "…" where the server could take it as either: a name where a table goes, and a value
    /// in the text that is kept.
    Either(String),
    Sign(char),
}

impl Tok {
    fn is(&self, word: &str) -> bool {
        matches!(self, Tok::Word(w) if w.eq_ignore_ascii_case(word))
    }

    fn is_any(&self, words: &[&str]) -> bool {
        words.iter().any(|w| self.is(w))
    }

    fn name(&self) -> Option<&str> {
        match self { Tok::Word(n) | Tok::Name(n) | Tok::Either(n) => Some(n), _ => None }
    }

    fn value(&self) -> bool {
        matches!(self, Tok::Value(_) | Tok::Either(_))
    }
}

/// How a driver's SQL is written, where it changes what is a value.
struct Dialect {
    /// "…" is a name, as the standard has it: MySQL and SQLite take it as a text too.
    names_in_quotes: bool,
    /// A backslash in a text is only itself.
    plain_backslash: bool,
    /// [name], in SQL Server; a list or a position elsewhere.
    names_in_brackets: bool,
}

impl Dialect {
    fn of(driver: &str) -> Dialect {
        let standard = ["RPostgres", "RPostgreSQL", "psycopg", "psycopg2", "duckdb"].contains(&driver);
        Dialect { names_in_quotes: standard, plain_backslash: standard || driver == "RSQLite", names_in_brackets: driver == "odbc" }
    }
}

/// A query's words, each with whether space comes before it. None when it can't be told for
/// sure where a text ends: then nothing says what is a value.
fn read(sql: &str, d: &Dialect) -> Option<Vec<(bool, Tok)>> {
    let c: Vec<char> = sql.chars().collect();
    let at = |i: usize| c.get(i).copied().unwrap_or('\0');
    let (mut out, mut i, mut space): (Vec<(bool, Tok)>, usize, bool) = (Vec::new(), 0, false);
    // To the closing quote, a doubled one being itself.
    let quoted = |from: usize, close: char, escapes: bool| -> Option<(String, usize)> {
        let (mut j, mut text) = (from, String::new());
        loop {
            match at(j) {
                '\0' if j >= c.len() => return None,
                '\\' if escapes => {
                    text.push(at(j + 1));
                    j += 2;
                }
                // Whether it escapes the quote depends on the server, and on how an old
                // PostgreSQL is set: no text that ended has a letter right after it.
                '\\' if matches!(close, '\'' | '"') && at(j + 1) == close && (!d.plain_backslash || at(j + 2).is_alphanumeric()) => return None,
                q if q == close && at(j + 1) == close => {
                    text.push(q);
                    j += 2;
                }
                q if q == close => return Some((text, j + 1)),
                other => {
                    text.push(other);
                    j += 1;
                }
            }
        }
    };
    let word = |ch: char| ch.is_alphanumeric() || ch == '_';
    while i < c.len() {
        let ch = c[i];
        if ch.is_whitespace() || ch.is_control() {
            (space, i) = (true, i + 1);
            continue;
        }
        if ch == '-' && at(i + 1) == '-' {
            while i < c.len() && c[i] != '\n' {
                i += 1;
            }
            space = true;
            continue;
        }
        if ch == '#' && !d.plain_backslash {
            return None; // A comment in MySQL.
        }
        if ch == '/' && at(i + 1) == '*' {
            let mut deep = 1;
            i += 2;
            while deep > 0 {
                match (at(i), at(i + 1)) {
                    _ if i >= c.len() => return None,
                    ('/', '*') => (deep, i) = (deep + 1, i + 2),
                    ('*', '/') => (deep, i) = (deep - 1, i + 2),
                    _ => i += 1,
                }
            }
            space = true;
            continue;
        }
        let tok = if ch == '\'' {
            let (text, end) = quoted(i + 1, '\'', false)?;
            i = end;
            Tok::Value(Some(text))
        } else if ch == '"' || ch == '`' {
            let (text, end) = quoted(i + 1, ch, false)?;
            i = end;
            // 12345678-9 or 12345678-K is a value, in whatever quotes.
            let letters = text.chars().filter(|c| c.is_alphabetic()).count();
            match () {
                () if letters == 0 || (letters == 1 && text.starts_with(|c: char| c.is_ascii_digit())) => Tok::Value(None),
                () if ch == '`' || d.names_in_quotes => Tok::Name(text),
                () => Tok::Either(text),
            }
        } else if ch == '[' && d.names_in_brackets && at(i + 1).is_alphabetic() {
            let (text, end) = quoted(i + 1, ']', false)?;
            i = end;
            Tok::Name(text)
        } else if ch == '$' && (at(i + 1) == '$' || at(i + 1).is_alphabetic() || at(i + 1) == '_') {
            // $$…$$ or $tag$…$tag$ is a text, $name a parameter.
            let tag: Vec<char> = c[i + 1..].iter().copied().take_while(|t| word(*t)).collect();
            let open = tag.len() + 2;
            if at(i + 1 + tag.len()) == '$' {
                let mark = &c[i..i + open];
                let body = i + open;
                let end = (body..c.len()).find(|&j| c[j..].starts_with(mark))?;
                i = end + open;
                Tok::Value(None)
            } else {
                i += 1;
                Tok::Sign('$')
            }
        } else if ch.is_ascii_digit() || (ch == '.' && at(i + 1).is_ascii_digit() && !matches!(out.last(), Some((_, Tok::Word(_) | Tok::Name(_))) if !space)) {
            // $1 is a parameter's place, not a value.
            let place = !space && matches!(out.last(), Some((_, Tok::Sign('$'))));
            let from = i;
            while word(at(i)) || at(i) == '.' || (matches!(at(i), '+' | '-') && matches!(at(i - 1), 'e' | 'E') && at(i + 1).is_ascii_digit() && !c[from..i].contains(&'x')) {
                i += 1;
            }
            if place && i - from <= 5 { Tok::Word(c[from..i].iter().collect()) } else { Tok::Value(None) }
        } else if word(ch) {
            let from = i;
            while word(at(i)) || (at(i) == '$' && i > from) {
                i += 1;
            }
            let text: String = c[from..i].iter().collect();
            // E'…', B'…', X'…', N'…': a text of its own kind, and only E's has escapes.
            if at(i) == '\'' && ["e", "b", "x", "n", "r"].contains(&text.to_lowercase().as_str()) {
                let (_, end) = quoted(i + 1, '\'', text.eq_ignore_ascii_case("e"))?;
                i = end;
                Tok::Value(None)
            } else {
                Tok::Word(text)
            }
        } else {
            i += 1;
            Tok::Sign(ch)
        };
        out.push((space && !out.is_empty(), tok));
        space = false;
    }
    Some(out)
}

/// The query without its values: `?` for each, and for a list of them, and for a list of
/// rows of them.
fn without_values(toks: &[(bool, Tok)]) -> String {
    let mut out: Vec<(bool, &Tok)> = Vec::new();
    let sign = |t: Option<&(bool, &Tok)>, s: &str| matches!(t, Some((_, Tok::Sign(c))) if s.contains(*c));
    let value = |t: Option<&(bool, &Tok)>| t.is_some_and(|(_, t)| t.value());
    for (space, tok) in toks {
        let n = out.len();
        let back = |k: usize| n.checked_sub(k).and_then(|i| out.get(i));
        if tok.value() {
            // Its sign is the value's, when it isn't a subtraction.
            let signed = sign(back(1), "+-") && !(value(back(2)) || sign(back(2), ")]") || matches!(back(2), Some((_, Tok::Name(_)))) || matches!(back(2), Some((_, Tok::Word(w))) if !keyword(w)));
            let k = usize::from(signed);
            if sign(back(1 + k), ",") && value(back(2 + k)) {
                out.truncate(n - 1 - k);
                continue;
            }
            if signed {
                let (before, _) = out.pop().unwrap_or((false, tok));
                out.push((before, tok));
                continue;
            }
        }
        out.push((*space, tok));
        // (?), (?) is a list of rows.
        let n = out.len();
        let back = |k: usize| n.checked_sub(k).and_then(|i| out.get(i));
        if sign(back(1), ")") && value(back(2)) && sign(back(3), "(") && sign(back(4), ",") && sign(back(5), ")") && value(back(6)) && sign(back(7), "(") {
            out.truncate(n - 4);
        }
    }
    let mut text = String::new();
    for (space, tok) in out {
        if space {
            text.push(' ');
        }
        match tok {
            Tok::Word(w) => text += w,
            Tok::Name(n) => text += &format!("\"{n}\""),
            Tok::Value(_) | Tok::Either(_) => text.push('?'),
            Tok::Sign(s) => text.push(*s),
        }
    }
    text
}

/// Words after which a minus sign isn't a subtraction.
fn keyword(w: &str) -> bool {
    ["select", "where", "and", "or", "not", "in", "between", "like", "limit", "offset", "then", "else", "when", "case", "by", "values", "set", "return", "returning", "on", "is"]
        .contains(&w.to_lowercase().as_str())
}

// ---- what it reads and what it changes

#[derive(Default, Debug, PartialEq)]
struct Touched {
    /// Tables, files DuckDB reads and functions of a schema, in the order they come.
    reads: Vec<String>,
    changes: Vec<String>,
}

/// The tables a query names: after FROM and JOIN, those it reads, and after INTO, UPDATE,
/// TABLE and the like those it changes. `files`: whether a text in their place is a file.
fn touched(toks: &[(bool, Tok)], files: bool) -> Touched {
    let t: Vec<&Tok> = toks.iter().map(|(_, t)| t).collect();
    let get = |i: usize| t.get(i).copied();
    let sign = |i: usize, s: char| matches!(get(i), Some(Tok::Sign(c)) if *c == s);
    let before = |i: usize, back: usize| i.checked_sub(back).and_then(get);
    let was = |i: usize, back: usize, words: &[&str]| before(i, back).is_some_and(|b| b.is_any(words));
    // Where each parenthesis ends, and for each word, the one it is in.
    let (mut ends, mut within, mut opened) = (vec![t.len(); t.len()], vec![t.len(); t.len()], Vec::new());
    for i in 0..t.len() {
        if sign(i, ')') {
            if let Some(o) = opened.pop() {
                ends[o] = i;
            }
        } else if sign(i, '(') {
            opened.push(i);
        }
    }
    opened.clear();
    for i in 0..t.len() {
        if sign(i, ')') {
            opened.pop();
        }
        within[i] = opened.last().map_or(t.len(), |&o: &usize| ends[o]);
        if sign(i, '(') {
            opened.push(i);
        }
    }
    // WITH name AS (…), name (columns) AS (…): a name of the query's own, from where its
    // text ends (or from WITH RECURSIVE) to where the query it is in does. Within its own
    // text, as in WITH cases AS (SELECT * FROM cases), the name is the table's.
    let mut own: Vec<(&str, usize, usize)> = Vec::new();
    for i in 1..t.len() {
        if !t[i].is("as") {
            continue;
        }
        let Some(body) = (i + 1..i + 4).find(|&j| !get(j).is_some_and(|w| w.is_any(&["not", "materialized"]))).filter(|&j| sign(j, '(')) else { continue };
        let mut k = i - 1;
        if sign(k, ')') {
            while k > 0 && !sign(k, '(') {
                k -= 1;
            }
            k = k.saturating_sub(1);
        }
        if was(k, 1, &["with", "recursive"]) || (k > 0 && sign(k - 1, ',')) {
            let with = (0..k).rev().find(|&w| t[w].is("with") && within[w] == within[k]).unwrap_or(k);
            let from = if get(with + 1).is_some_and(|w| w.is("recursive")) { with } else { ends[body] };
            own.extend(get(k).and_then(Tok::name).map(|n| (n, from, within[k])));
        }
    }
    /// What comes next, in its place.
    #[derive(Clone, Copy, PartialEq)]
    enum Next { Nothing, Read, Change }
    let mut out = Touched::default();
    // For each parenthesis open: whether it is a function's with a FROM of its own, as in
    // extract(year FROM day), and what a comma brings in it, in a FROM's list or a DROP's.
    let mut open = vec![(false, Next::Nothing)];
    let (mut next, mut i) = (Next::Nothing, 0);
    let starts = |i: usize| i == 0 || sign(i - 1, ';') || sign(i - 1, '(') || sign(i - 1, ')');
    while i < t.len() {
        let tok = t[i];
        match tok {
            Tok::Sign('(') => {
                let inner = was(i, 1, &["extract", "substring", "trim", "overlay", "position"]);
                open.push((inner, Next::Nothing));
                // FROM (a JOIN b ON …) goes on with a table; FROM (SELECT …) doesn't.
                if next == Next::Change {
                    next = Next::Nothing;
                }
            }
            Tok::Sign(')') => {
                if open.len() > 1 {
                    open.pop();
                }
                next = Next::Nothing;
            }
            Tok::Sign(',') => next = open.last().map_or(Next::Nothing, |o| o.1),
            Tok::Sign(';') => (open, next) = (vec![(false, Next::Nothing)], Next::Nothing),
            Tok::Value(Some(file)) if next == Next::Read => {
                if files {
                    push(&mut out.reads, &file_name(file));
                }
                next = Next::Nothing;
            }
            Tok::Word(_) if tok.is("from") => {
                let inner = open.last().is_some_and(|o| o.0);
                if let Some(o) = open.last_mut().filter(|_| inner) {
                    o.0 = false;
                } else if was(i, 1, &["delete"]) {
                    next = Next::Change;
                } else if !(was(i, 1, &["distinct"]) && was(i, 2, &["is", "not"])) {
                    next = Next::Read;
                    if let Some(o) = open.last_mut() {
                        o.1 = next;
                    }
                }
            }
            Tok::Word(_) if tok.is("join") => next = Next::Read,
            // DELETE … USING other; JOIN … USING (columns) names none.
            Tok::Word(_) if tok.is("using") => {
                if !sign(i + 1, '(') {
                    next = Next::Read;
                    if let Some(o) = open.last_mut() {
                        o.1 = next;
                    }
                }
            }
            Tok::Word(_) if tok.is("into") => next = Next::Change,
            Tok::Word(_) if tok.is_any(&["update", "truncate", "copy"]) && starts(i) => {
                next = Next::Change;
                if let Some(o) = open.last_mut().filter(|_| tok.is("truncate")) {
                    o.1 = next;
                }
            }
            Tok::Word(_) if tok.is("table") && starts(i) => next = Next::Read,
            Tok::Word(_) if tok.is_any(&["table", "view"]) && !starts(i) => {
                next = Next::Change;
                if let Some(o) = open.last_mut().filter(|_| was(i, 1, &["drop"])) {
                    o.1 = next;
                }
            }
            Tok::Word(_) if next != Next::Nothing && tok.is_any(&["only", "lateral", "if", "not", "exists", "concurrently"]) => {}
            Tok::Word(_) if tok.is_any(&["where", "group", "order", "having", "limit", "union", "except", "intersect", "set", "select", "returning", "window", "values", "fetch", "offset", "with", "qualify"]) => {
                if let Some(o) = open.last_mut() {
                    o.1 = Next::Nothing;
                }
                next = Next::Nothing;
            }
            Tok::Word(_) | Tok::Name(_) | Tok::Either(_) => {
                // schema.table, or schema.function(…), which reads tables it doesn't name.
                let mut end = i;
                while sign(end + 1, '.') && get(end + 2).and_then(Tok::name).is_some() {
                    end += 2;
                }
                let parts: Vec<&str> = (i..=end).step_by(2).filter_map(|k| get(k).and_then(Tok::name)).collect();
                let called = sign(end + 1, '(') && next != Next::Change;
                if called {
                    if parts.len() > 1 && !parts[0].eq_ignore_ascii_case("pg_catalog") {
                        push(&mut out.reads, &format!("{}()", joined(&parts)));
                    }
                    let reader = parts.last().is_some_and(|f| ["read_", "parquet_", "sniff_"].iter().any(|r| f.to_lowercase().starts_with(r)));
                    if files && reader {
                        let first = end + 2 + usize::from(sign(end + 2, '['));
                        for k in (first..t.len()).step_by(2) {
                            let Some(Tok::Value(Some(file))) = get(k) else { break };
                            push(&mut out.reads, &file_name(file));
                            if !sign(k + 1, ',') {
                                break;
                            }
                        }
                    }
                } else if next != Next::Nothing && !(next == Next::Read && parts.len() == 1 && own.iter().any(|(o, from, to)| (*from..*to).contains(&i) && o.eq_ignore_ascii_case(parts[0]))) {
                    push(if next == Next::Read { &mut out.reads } else { &mut out.changes }, &joined(&parts));
                }
                next = Next::Nothing;
                i = end;
            }
            Tok::Sign(_) | Tok::Value(_) => next = Next::Nothing,
        }
        i += 1;
    }
    // COPY table TO … reads it, and what comes FROM STDIN is the script's own.
    if t.first().is_some_and(|w| w.is("copy")) {
        out.reads.retain(|r| !["stdin", "program"].contains(&r.to_lowercase().as_str()));
    }
    if t.first().is_some_and(|w| w.is("copy")) && t.iter().any(|w| w.is("to")) && !t.iter().any(|w| w.is("from")) {
        for c in std::mem::take(&mut out.changes) {
            push(&mut out.reads, &c);
        }
    }
    let changed = out.changes.clone();
    out.reads.retain(|r| !changed.contains(r));
    out
}

fn push(list: &mut Vec<String>, name: &str) {
    if !name.is_empty() && !list.iter().any(|n| n == name) {
        list.push(name.into());
    }
}

/// A name of several parts, each in quotes only where it has to be.
fn joined(parts: &[&str]) -> String {
    parts.iter().map(|p| {
        let plain = p.chars().all(|c| c.is_alphanumeric() || c == '_');
        if plain { (*p).to_string() } else { format!("\"{p}\"") }
    }).collect::<Vec<_>>().join(".")
}

/// A file DuckDB reads, by its name; an address's without what may come with it (a user, a key).
fn file_name(file: &str) -> String {
    let file = file.split(['?', '\n']).next().unwrap_or("");
    let safe = !file.contains(['@', '=']) && file.chars().count() <= 300;
    if safe { file.to_string() } else { String::new() }
}

/// A table the server keeps about itself.
fn systems(table: &str) -> bool {
    let t = table.to_lowercase();
    ["pg_", "information_schema.", "sqlite_", "duckdb_"].iter().any(|p| t.starts_with(p))
}

// ---- what a run asked

/// One query of a database: the same one again, with other values, is counted.
#[derive(Default)]
struct Asked {
    what: Touched,
    /// Without its values; None when it couldn't be read, or it was a table by its name.
    sql: Option<String>,
    unread: bool,
    times: u64,
    rows: u64,
    /// Of its times: those whose rows weren't counted, and those whose rows weren't all fetched.
    uncounted: u64,
    partial: u64,
    changed: u64,
    first: f64,
    last: f64,
}

#[derive(PartialEq)]
struct Source {
    driver: String,
    host: String,
    port: String,
    database: String,
}

/// What a run asked databases, from `folder`, where R or Python noted it, which goes: as
/// fields of its entry in the log, `databases` and, when a driver couldn't be watched,
/// `databases_unwatched`; `databases_more`, the queries past the ones noted one by one.
/// Checked again here since the files come from the run.
pub(crate) fn of(folder: &Path, root: &Path) -> Vec<(&'static str, Value)> {
    let mut files: Vec<_> = std::fs::read_dir(folder).into_iter().flatten().flatten().map(|e| e.path()).collect();
    files.sort();
    let (mut found, mut unwatched, mut over): (Vec<(Source, Vec<Asked>)>, bool, u64) = (Vec::new(), false, 0);
    let (mut sources, mut all) = (Vec::new(), Vec::new());
    for f in files {
        let text = String::from_utf8_lossy(&std::fs::read(f).unwrap_or_default()).into_owned();
        let (mut asked, mut past) = (Vec::new(), 0);
        for line in text.lines().filter_map(|l| crate::json::parse(l).ok()) {
            if !line.get("source").is_null() {
                sources.push((line.get("source").clone(), source(&line, root)));
            } else if let Some(n) = whole(line.get("over")) {
                past = n;
            } else if line.get("unwatched") == &Value::Bool(true) {
                unwatched = true;
            } else if line.get("from").is_null() {
                // The rows one of them gave, so far.
                if let Some(e) = asked.iter_mut().rfind(|e: &&mut Value| e.get("n") == line.get("n")) {
                    e.set("rows", line.get("rows").clone());
                    e.set("all", line.get("all").clone());
                }
            } else {
                asked.push(line);
            }
        }
        over += past;
        all.extend(asked);
    }
    for e in &all {
        // A fork that asks on a connection made before it: the process that made it said
        // where it is, in its own file.
        let Some((_, source)) = sources.iter().find(|(name, _)| name == e.get("from")) else { continue };
        let Some(one) = query(e, source) else { continue };
        let at = found.iter().position(|(s, _)| s == source).unwrap_or_else(|| {
            let Source { driver, host, port, database } = source;
            found.push((Source { driver: driver.clone(), host: host.clone(), port: port.clone(), database: database.clone() }, Vec::new()));
            found.len() - 1
        });
        add(&mut found[at].1, one);
    }
    let _ = std::fs::remove_dir_all(folder);
    let mut out = Vec::new();
    if !found.is_empty() {
        out.push(("databases", Value::Arr(found.iter().map(|(s, asked)| in_log(s, asked)).collect())));
    }
    if over > 0 {
        out.push(("databases_more", (over as f64).into()));
    }
    if unwatched {
        out.push(("databases_unwatched", true.into()));
    }
    out
}

fn whole(v: &Value) -> Option<u64> {
    v.num().filter(|n| n.is_finite() && *n >= 0.0).map(|n| n as u64)
}

/// A database as its connection names it. A name can be a file's (SQLite, DuckDB), then from
/// the project, or an address with a key after it, which goes.
fn source(line: &Value, root: &Path) -> Source {
    let text = |k: &str| crate::term::clip(&crate::audit::one_line(line.get(k).str().unwrap_or("")), 200);
    let mut database = text("database").split('?').next().unwrap_or("").to_string();
    if database.contains(['@', '=']) {
        database.clear();
    }
    if database.starts_with('/') {
        database = crate::verify::shown_path(Path::new(&database), root);
    }
    let host = text("host");
    Source { driver: text("driver"), host: if host.contains(['@', '=']) { String::new() } else { host }, port: text("port").trim_end_matches(".0").into(), database }
}

/// One query noted, or None when it reads none of the user's data: what a client asks the
/// server about itself, a setting, `SELECT 1`, the columns dplyr asks for first, or a
/// query of data frames in a DuckDB in memory.
fn query(e: &Value, source: &Source) -> Option<Asked> {
    let (rows, changed) = (whole(e.get("rows")), whole(e.get("changed")));
    let at = e.get("at").num().unwrap_or(0.0);
    let mut one = Asked { times: 1, first: at, last: at, ..Asked::default() };
    if let Some(table) = e.get("table").str() {
        let table = crate::audit::one_line(table).replace('"', "");
        let list = if e.get("reads") == &Value::Bool(true) { &mut one.what.reads } else { &mut one.what.changes };
        push(list, &table);
    } else {
        let text = e.get("sql").str().unwrap_or("");
        if rows == Some(0) && text.trim_end().ends_with("WHERE (0 = 1)") {
            return None;
        }
        match read(text, &Dialect::of(&source.driver)).filter(|t| !t.is_empty()) {
            Some(toks) => {
                if toks[0].1.is_any(&["explain", "show", "set", "pragma"]) {
                    return None;
                }
                one.what = touched(&toks, source.driver == "duckdb");
                one.sql = Some(without_values(&toks));
                // A procedure, which doesn't say what it reads.
                one.unread = one.what == Touched::default() && toks[0].1.is_any(&["call", "exec", "execute"]);
            }
            None => one.unread = true,
        }
    }
    let Touched { reads, changes } = &mut one.what;
    reads.retain(|t| !systems(t));
    if source.database == ":memory:" {
        // A file, or another database's table it has attached, and not a data frame's name.
        reads.retain(|t| t.contains(['.', '/']));
        changes.retain(|t| t.contains('.'));
    }
    if reads.is_empty() && changes.is_empty() && !one.unread {
        return None;
    }
    if !changes.is_empty() {
        one.changed = changed.unwrap_or(0);
    }
    match rows.or(changed.filter(|_| one.what.changes.is_empty())) {
        Some(n) => one.rows = n,
        None if !one.what.changes.is_empty() => {}
        None => one.uncounted = 1,
    }
    one.partial = u64::from(e.get("all") == &Value::Bool(false));
    Some(one)
}

fn add(list: &mut Vec<Asked>, one: Asked) {
    match list.iter_mut().find(|a| a.sql == one.sql && a.what == one.what && a.unread == one.unread) {
        Some(a) => {
            a.times += 1;
            a.rows += one.rows;
            a.uncounted += one.uncounted;
            a.partial += one.partial;
            a.changed += one.changed;
            (a.first, a.last) = (a.first.min(one.first), a.last.max(one.last));
        }
        None => list.push(one),
    }
}

fn in_log(s: &Source, asked: &[Asked]) -> Value {
    let mut v = Value::obj();
    for (k, t) in [("driver", &s.driver), ("host", &s.host), ("port", &s.port), ("database", &s.database)] {
        if !t.is_empty() {
            v.set(k, t.as_str().into());
        }
    }
    let names = |l: &[String]| Value::Arr(l.iter().take(MOST).map(|t| crate::term::clip(t, 200).into()).collect());
    v.set("queries", Value::Arr(asked.iter().take(MOST).map(|a| {
        let mut q = Value::obj();
        for (k, l) in [("reads", &a.what.reads), ("changes", &a.what.changes)] {
            if !l.is_empty() {
                q.set(k, names(l));
            }
        }
        q.set("times", (a.times as f64).into());
        // What a change gives back is nothing, unless it says so (RETURNING).
        if a.uncounted < a.times && (a.what.changes.is_empty() || a.rows > 0) {
            q.set("rows", (a.rows as f64).into());
        }
        for (k, n) in [("uncounted", a.uncounted), ("partial", a.partial), ("changed", a.changed)] {
            if n > 0 {
                q.set(k, (n as f64).into());
            }
        }
        q.set("first", when(a.first).into());
        if when(a.last) != when(a.first) {
            q.set("last", when(a.last).into());
        }
        if let Some(sql) = &a.sql {
            q.set("sql", crate::term::clip(sql, TEXT_MOST).into());
            q.set("sha256", crate::sha256::sha256_hex(sql.as_bytes()).into());
        }
        if a.unread {
            q.set("unread", true.into());
        }
        q
    }).collect()));
    if asked.len() > MOST {
        v.set("more", ((asked.len() - MOST) as f64).into());
    }
    v
}

fn when(at: f64) -> String {
    let (y, mo, d, h, mi, s) = crate::env::local_at(at as i64);
    format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02}")
}

// ---- as it is said

/// A database in a few words: `clinic on db.example.org:5432`, or its file.
pub(crate) fn place(d: &Value) -> String {
    let s = |k: &str| crate::audit::one_line(d.get(k).str().unwrap_or(""));
    let name = match s("database").as_str() {
        "" => s("driver"),
        ":memory:" => trf!("{} in memory", "{} en memoria", s("driver")),
        d => d.to_string(),
    };
    match (s("host").as_str(), s("port").as_str()) {
        ("", _) => name,
        // A socket of this computer's.
        (h, _) if h.starts_with('/') => trf!("{name} on this computer", "{name} en este computador"),
        (h, "") => trf!("{name} on {h}", "{name} en {h}"),
        (h, p) => trf!("{name} on {h}:{p}", "{name} en {h}:{p}"),
    }
}

/// A query's tables, those it changes first.
pub(crate) fn tables(q: &Value) -> String {
    let list = |k: &str| q.get(k).arr().iter().filter_map(Value::str).map(crate::audit::one_line).collect::<Vec<_>>().join(", ");
    match (list("changes"), list("reads")) {
        (c, r) if c.is_empty() && r.is_empty() => tr("a query Corral couldn't read", "una consulta que Corral no pudo leer").into(),
        (c, r) if c.is_empty() => r,
        (c, r) if r.is_empty() => trf!("changed {c}", "cambió {c}"),
        (c, r) => trf!("changed {c} from {r}", "cambió {c} desde {r}"),
    }
}

/// How many rows a query gave or changed, and what isn't known of them.
pub(crate) fn rows(q: &Value) -> String {
    let n = |k: &str| q.get(k).num().unwrap_or(0.0) as u64;
    let times = n("times").max(1);
    let changes = !q.get("changes").arr().is_empty();
    let some = |n: u64| if n == 1 { tr("1 row", "1 fila").to_string() } else { trf!("{} rows", "{} filas", thousands(n)) };
    let mut out = match (changes, q.get("rows").num()) {
        (true, _) => if n("changed") > 0 { some(n("changed")) } else { String::new() },
        (false, Some(r)) => some(r as u64),
        (false, None) => tr("its rows weren't counted", "no se contaron sus filas").into(),
    };
    let mut also = |t: String| {
        if !out.is_empty() {
            out += ", ";
        }
        out += &t;
    };
    if times > 1 {
        also(trf!("{} queries", "{} consultas", thousands(times)));
    }
    if n("partial") > 0 && !changes {
        also(tr("it didn't fetch them all", "no las leyó todas").into());
    }
    if n("uncounted") > 0 && n("uncounted") < times {
        also(tr("not all counted", "no todas contadas").into());
    }
    out
}

/// Whether anything was seen of what a run asked databases.
pub(crate) fn any(e: &Value) -> bool {
    !e.get("databases").arr().is_empty() || e.get("databases_more").num().unwrap_or(0.0) > 0.0
}

/// What an entry's run asked databases, one line for each query: "clinic on
/// db.example.org:5432: visits, 2,887 rows". Names and counts, never values.
pub(crate) fn lines(e: &Value) -> Vec<String> {
    let mut out = Vec::new();
    let mut more = e.get("databases_more").num().unwrap_or(0.0) as usize;
    for d in e.get("databases").arr() {
        more += d.get("more").num().unwrap_or(0.0) as usize;
        for q in d.get("queries").arr() {
            let rows = rows(q);
            out.push(format!("{}: {}{}{rows}", place(d), tables(q), if rows.is_empty() { "" } else { ", " }));
        }
    }
    if out.len() > LINES_MOST {
        more += out.len() - LINES_MOST;
        out.truncate(LINES_MOST);
    }
    if more > 0 {
        out.push(trf!("and {more} more queries", "y {more} consultas más"));
    }
    out
}

/// Libraries that ask a database, or read data from elsewhere, in a way Corral doesn't see.
const UNSEEN: &[&str] = &[
    "RODBC", "bigrquery", "mongolite", "sparklyr", "adbcdrivermanager",
    "duckdb", "pymysql", "MySQLdb", "mysql", "oracledb", "cx_Oracle", "pyodbc", "pymssql", "asyncpg", "connectorx", "adbc_driver_manager",
    "snowflake", "clickhouse_connect", "pymongo", "pyspark",
];

/// Of the packages a run loaded, those whose queries aren't in its record. R's duckdb goes
/// through DBI; Python's doesn't (py/corral_queries.py).
pub(crate) fn unseen(e: &Value) -> Vec<String> {
    let python = e.get("lang").str() == Some("python");
    e.get("loaded").arr().iter().filter_map(|l| l.str()?.split(' ').next())
        .filter(|n| UNSEEN.contains(n) && (python || *n != "duckdb")).map(String::from).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(driver: &str, sql: &str) -> Option<String> {
        read(sql, &Dialect::of(driver)).map(|t| without_values(&t))
    }

    fn named(sql: &str) -> (Vec<String>, Vec<String>) {
        let t = touched(&read(sql, &Dialect::of("RPostgres")).unwrap(), false);
        (t.reads, t.changes)
    }

    /// No text, number or comment of a query is kept, however it is written; what can't be
    /// read for sure isn't kept at all.
    #[test]
    fn a_query_is_kept_without_its_values() {
        for (sql, kept) in [
            ("SELECT * FROM t WHERE rut = '1-9'", "SELECT * FROM t WHERE rut = ?"),
            ("select 'it''s 1-9',\n\t2", "select ?"),
            (r"select E'a\'1-9', x", "select ?, x"),
            (r"select 'C:\', x", "select ?, x"),
            ("select $$1-9$$, x, $a$1 $b$ 9$a$", "select ?, x, ?"),
            ("select 1 /* 1-9 /* in */ it */ + a -- 1-9", "select ? + a"),
            ("select * from t where n = -15.5e-3 or c in (1, -2,3) or d in ('a')", "select * from t where n = ? or c in (?) or d in (?)"),
            ("select a-1, b - 2, 0x1F, 12345678K from s_2026.t1", "select a-?, b - ? from s_2026.t1"),
            ("insert into t values ('1-9', 33), ('2-7', 4)", "insert into t values (?)"),
            ("select U&'1-9', N'x', B'01'", "select U&?"),
            ("select d >= date'2026-01-01', '5'::int", "select d >= date?::int"),
            (r#"select "Edad" , "12345678-9", "x1", "1234567-K" from t"#, r#"select "Edad" , ?, "x1", ? from t"#),
            ("select $12345678, $2", "select $?, $2"),
            ("select * from t where a = $1 and b = %s and c = %(rut)s and d = :x and e = ?", "select * from t where a = $1 and b = %s and c = %(rut)s and d = :x and e = ?"),
            ("select x[1], .5 from t", "select x[?], ? from t"),
        ] {
            assert_eq!(said("RPostgres", sql).as_deref(), Some(kept), "{sql}");
        }
        for sql in [r"select 'it\'s Juan\'s'", "select 'Juan", "select \"Juan", "select 1 /* Juan", "select $a$ Juan $b$"] {
            assert_eq!(said("RPostgres", sql), None, "{sql}");
        }
        // Where "…" can be a text, a backslash can escape a quote, and # starts a comment.
        assert_eq!(said("RMariaDB", r#"select `edad` from t where n = "Juan""#).as_deref(), Some(r#"select "edad" from t where n = ?"#));
        assert_eq!(said("RMariaDB", r"select 'it\'s Juan'"), None);
        assert_eq!(said("RMariaDB", r#"select * from t where n = "a\"Juan\"b""#), None);
        assert_eq!(said("RMariaDB", "select 1 # Juan"), None);
        assert_eq!(said("odbc", "select [Nombre Paciente] from [dbo].[pacientes] where n = 'Juan'").as_deref(), Some(r#"select "Nombre Paciente" from "dbo"."pacientes" where n = ?"#));
    }

    /// The tables it reads and those it changes, and not what only looks like one.
    #[test]
    fn a_query_names_its_tables() {
        let v = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        for (sql, reads, changes) in [
            ("SELECT a FROM datos.pacientes p, egresos AS e JOIN \"Otra\".\"Tabla\" t ON (t.id = e.id) WHERE x IN (SELECT y FROM z)", &["datos.pacientes", "egresos", "Otra.Tabla", "z"][..], &[][..]),
            ("WITH a AS (SELECT * FROM uno), b (x, y) AS MATERIALIZED (SELECT * FROM a JOIN dos USING (id)) SELECT * FROM a, b, tres", &["uno", "dos", "tres"], &[]),
            ("SELECT extract(year FROM fecha), trim(both ' ' FROM nombre), a IS DISTINCT FROM b FROM t", &["t"], &[]),
            ("SELECT * FROM (a LEFT JOIN b ON a.i = b.i), LATERAL (SELECT 1) s, c ORDER BY x, y", &["a", "b", "c"], &[]),
            ("SELECT * FROM generate_series(1, 3) g, datos.casos(2026)", &["datos.casos()"], &[]),
            ("SELECT datos.refrescar(1), pg_catalog.version()", &["datos.refrescar()"], &[]),
            ("INSERT INTO resumen (a, b) SELECT a, b FROM casos ON CONFLICT DO UPDATE SET a = 1", &["casos"], &["resumen"]),
            ("UPDATE casos SET a = 1 FROM otros WHERE x", &["otros"], &["casos"]),
            ("DELETE FROM casos USING otros", &["otros"], &["casos"]),
            ("WITH v AS (SELECT 1) UPDATE casos SET a = 1", &[], &["casos"]),
            ("CREATE TABLE IF NOT EXISTS nueva AS SELECT * FROM casos", &["casos"], &["nueva"]),
            ("CREATE TEMP TABLE \"tmp-1\" (a int)", &[], &["\"tmp-1\""]),
            ("DROP TABLE IF EXISTS vieja, s.mas CASCADE; TRUNCATE otra, tercera", &[], &["vieja", "s.mas", "otra", "tercera"]),
            ("ALTER TABLE casos ADD COLUMN a int, ADD COLUMN b int", &[], &["casos"]),
            ("WITH casos AS (SELECT * FROM casos WHERE a) SELECT * FROM casos", &["casos"], &[]),
            ("WITH RECURSIVE r AS (SELECT * FROM raiz UNION ALL SELECT * FROM r JOIN hojas ON x) SELECT * FROM r", &["raiz", "hojas"], &[]),
            ("SELECT * FROM casos WHERE EXISTS (WITH casos AS (SELECT * FROM otros) SELECT 1 FROM casos)", &["casos", "otros"], &[]),
            ("WITH v AS (SELECT 1) INSERT INTO v SELECT * FROM v", &[], &["v"]),
            ("SELECT * FROM casos FOR UPDATE", &["casos"], &[]),
            ("COPY casos TO STDOUT", &["casos"], &[]),
            ("COPY casos FROM STDIN", &[], &["casos"]),
            ("SELECT 1", &[], &[]),
        ] {
            assert_eq!(named(sql), (v(reads), v(changes)), "{sql}");
        }
        // "…" is a name where a table goes, though its text isn't kept.
        let server = read(r#"SELECT "Edad" FROM "dbo"."Casos" WHERE n = "Juan""#, &Dialect::of("odbc")).unwrap();
        assert_eq!((touched(&server, false).reads, without_values(&server).as_str()), (v(&["dbo.Casos"]), "SELECT ? FROM ?.? WHERE n = ?"));
        let duck = |sql: &str| touched(&read(sql, &Dialect::of("duckdb")).unwrap(), true).reads;
        assert_eq!(duck("SELECT * FROM 'data/a.parquet' JOIN read_csv(['b.csv', 'c.csv'], delim = ';') USING (id)"), v(&["data/a.parquet", "b.csv", "c.csv"]));
        assert_eq!(duck("FROM read_parquet('s3://b/x.parquet?key=1') WHERE n = 'Juan'"), v(&["s3://b/x.parquet"]));
        assert!(duck("FROM 'postgres://ana:clave@h/db'").is_empty());
    }

    /// What R and Python noted becomes the log's record, and the notes, which have the
    /// queries whole, go.
    #[test]
    fn what_a_run_asked_is_recorded_without_its_values() {
        let gone = crate::testdir::Gone::empty(std::env::temp_dir().join(format!("corral-queries-{}", std::process::id())));
        let folder = gone.0.join("queries");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("10.jsonl"), r#"{"source":"10.1","driver":"RPostgres","host":"db.example.org","port":"5432","database":"clinic"}
{"n":1,"from":"10.1","at":1798900000.5,"sql":"SELECT * FROM visits WHERE day >= '2026-09-01' AND id = '12345678-9'","rows":100}
{"n":2,"from":"10.1","at":1798900005.5,"sql":"SELECT * FROM visits WHERE day >= '2026-10-01' AND id = '11111111-1'","rows":150}
{"n":3,"from":"10.1","at":1798900006,"sql":"SELECT id FROM people"}
{"n":3,"rows":1000,"all":false}
{"n":3,"rows":2500,"all":false}
{"n":4,"from":"10.1","at":1798900007,"sql":"SET TIME ZONE 'UTC'"}
{"n":5,"from":"10.1","at":1798900007,"sql":"SELECT * FROM visits AS q01 WHERE (0 = 1)","rows":0}
{"n":6,"from":"10.1","at":1798900007,"sql":"SELECT oid FROM pg_type","rows":600}
{"n":7,"from":"10.1","at":1798900008,"sql":"UPDATE visits SET done = true WHERE id = '12345678-9'","changed":3}
{"n":8,"from":"10.1","at":1798900008,"sql":"SELECT 'Juan","rows":4}
{"n":9,"from":"10.1","at":1798900009,"table":"lookup","reads":true,"rows":12}
{"n":10,"from":"10.1","at":1798900009,"sql":"SELECT * FROM big"}
not a line
{"over":7}
"#).unwrap();
        std::fs::write(folder.join("11.jsonl"), r#"{"source":"11.1","driver":"RPostgres","host":"db.example.org","port":"5432","database":"clinic"}
{"n":1,"from":"11.1","at":1798900001,"sql":"SELECT * FROM visits WHERE day >= '2026-11-01' AND id = '1-9'","rows":50,"all":true}
{"source":"11.2","driver":"duckdb","host":null,"port":null,"database":":memory:"}
{"n":2,"from":"11.2","at":1798900001,"sql":"SELECT avg(x) FROM df","rows":1}
{"n":3,"from":"11.2","at":1798900001,"sql":"FROM 'raw/a.parquet'","rows":8}
{"source":"11.3","driver":"duckdb","host":null,"port":null,"database":"md:sales?motherduck_token=abc"}
{"n":4,"from":"11.3","at":1798900001,"sql":"FROM orders","rows":8}
{"n":5,"from":"10.1","at":1798900001,"table":"lookup","reads":true,"rows":1}
"#).unwrap();
        let facts = of(&folder, &gone.0);
        assert!(!folder.exists(), "the queries as they were sent stay on disk");
        let mut e = Value::obj();
        for (k, v) in facts {
            e.set(k, v);
        }
        let text = e.to_json();
        for value in ["12345678", "11111111", "2026-09", "Juan", "1-9", "abc", "token"] {
            assert!(!text.contains(value), "{value}: {text}");
        }
        assert_eq!(lines(&e), [
            tr("clinic on db.example.org:5432: visits, 300 rows, 3 queries", "clinic en db.example.org:5432: visits, 300 filas, 3 consultas"),
            tr("clinic on db.example.org:5432: people, 2,500 rows, it didn't fetch them all", "clinic en db.example.org:5432: people, 2.500 filas, no las leyó todas"),
            tr("clinic on db.example.org:5432: changed visits, 3 rows", "clinic en db.example.org:5432: cambió visits, 3 filas"),
            tr("clinic on db.example.org:5432: a query Corral couldn't read, 4 rows", "clinic en db.example.org:5432: una consulta que Corral no pudo leer, 4 filas"),
            tr("clinic on db.example.org:5432: lookup, 13 rows, 2 queries", "clinic en db.example.org:5432: lookup, 13 filas, 2 consultas"),
            tr("clinic on db.example.org:5432: big, its rows weren't counted", "clinic en db.example.org:5432: big, no se contaron sus filas"),
            tr("duckdb in memory: raw/a.parquet, 8 rows", "duckdb en memoria: raw/a.parquet, 8 filas"),
            tr("md:sales: orders, 8 rows", "md:sales: orders, 8 filas"),
            tr("and 7 more queries", "y 7 consultas más"),
        ]);
        let visits = &e.get("databases").arr()[0].get("queries").arr()[0];
        assert_eq!(visits.get("sql").str(), Some("SELECT * FROM visits WHERE day >= ? AND id = ?"));
        assert!(visits.get("first").str().is_some_and(|f| f.len() == 19) && visits.get("last") != visits.get("first") && !visits.get("last").is_null());
        assert_eq!(visits.get("sha256").str(), Some(crate::sha256::sha256_hex(b"SELECT * FROM visits WHERE day >= ? AND id = ?").as_str()));
        // A run that asked nothing says nothing.
        assert!(of(&folder, &gone.0).is_empty() && lines(&Value::obj()).is_empty());
    }

    #[test]
    fn a_library_corral_doesnt_see_is_named() {
        let e = |lang: &str| crate::json::parse(&format!(r#"{{"lang":"{lang}","loaded":["R 4.6.1","duckdb 2.0.1","DBI 1.4.0","pyodbc 5.1"]}}"#)).unwrap();
        assert_eq!(unseen(&e("r")), ["pyodbc"]);
        assert_eq!(unseen(&e("python")), ["duckdb", "pyodbc"]);
    }
}
