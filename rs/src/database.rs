//! The project's PostgreSQL in Mirador's Database tab: its tables, the SQL you write and
//! what to take to the console, read-only. The connection is the one the project already
//! has in its .env or .Renviron. DuckDB's postgres extension speaks to the server, and
//! every query runs there (postgres_query), so only the rows shown travel.
//!
//! Each database gets a DuckDB of its own, apart from the one the tables use: a slow query
//! holds up nothing else. The password reaches it in its environment, as libpq reads it
//! (PGPASSWORD): never in SQL, on a command line or in what the page gets.
//!
//! Read-only three times over: what you write only runs as a subquery (SELECT * FROM (…)),
//! DuckDB attaches the database READ_ONLY, and the server gets
//! default_transaction_read_only. What the user of the .env may do is still the real limit:
//! a function that acts outside a transaction (pg_terminate_backend) is PostgreSQL's to refuse.

use crate::duckdb::Session;
use crate::env;
use crate::i18n::tr;
use crate::json::{obj, Value};
use crate::mirador::{conditions, session_dir, sql_ident, sql_lit};
use crate::table;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{mpsc, Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Rows kept of what a query you wrote returns: paging, sorting and filtering them asks
/// the server nothing. The console gets all of them.
const KEPT_ROWS: usize = 10_000;
/// A longer text is cut on its way to the page.
const LONG_TEXT: usize = 20_000;
/// A database left alone this long is closed, and so is one no page looks at.
const IDLE: Duration = Duration::from_secs(600);
const NO_PAGE: Duration = Duration::from_secs(60);
/// Views the page can still ask for; older ones are forgotten.
const VIEWS_KEPT: usize = 12;

type Query = HashMap<String, String>;
/// Whether the page still waits for the answer: it hangs up to cancel.
pub(crate) type Open<'a> = &'a (dyn Fn() -> bool + Sync);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// --------------------------------------------------------------------------- the project's connections

/// A connection of the project: the environment libpq needs, and what the page may know of it.
#[derive(Clone, PartialEq)]
struct Connection {
    id: String,
    /// The names it comes from: DB, ALMA_DB, DATABASE_URL, PG…
    name: String,
    from: String,
    vars: Vec<(String, String)>,
}

impl Connection {
    fn var(&self, name: &str) -> &str {
        self.vars.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str()).unwrap_or("")
    }

    /// What the page gets: never the user nor the password.
    fn shown(&self) -> Value {
        obj(vec![("id", self.id.as_str().into()), ("name", self.name.as_str().into()), ("from", self.from.as_str().into()),
                 ("database", self.var("PGDATABASE").into()), ("host", self.var("PGHOST").into())])
    }
}

/// The variables of a .env or .Renviron: NAME=value, with or without `export`, quotes or a
/// comment after the value.
fn parse_env(text: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for line in text.trim_start_matches('\u{feff}').lines() {
        let line = line.trim();
        let line = line.strip_prefix("export ").unwrap_or(line);
        let Some((name, value)) = line.split_once('=') else { continue };
        let name = name.trim();
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            continue;
        }
        let value = value.trim();
        let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''));
        let closed = quote.and_then(|q| value[1..].find(q).map(|end| &value[1..1 + end]));
        let value = match closed {
            Some(inside) => inside,
            None => value.find(" #").map(|p| value[..p].trim_end()).unwrap_or(value),
        };
        out.retain(|(n, _)| n != name); // the last one wins
        out.push((name.to_string(), value.to_string()));
    }
    out
}

/// postgres://user:password@host:port/database?sslmode=require, as libpq's variables.
fn parse_url(url: &str) -> Option<Vec<(String, String)>> {
    let (scheme, rest) = url.split_once("://")?;
    if !matches!(scheme.split('+').next(), Some("postgres" | "postgresql")) {
        return None;
    }
    let (rest, params) = rest.split_once('?').unwrap_or((rest, ""));
    let (place, database) = rest.split_once('/').unwrap_or((rest, ""));
    let (who, place) = place.rsplit_once('@').unwrap_or(("", place));
    let (user, password) = who.split_once(':').unwrap_or((who, ""));
    // An IPv6 address comes in brackets.
    let (host, port) = match place.rsplit_once(':') {
        Some((h, p)) if p.chars().all(|c| c.is_ascii_digit()) => (h, p),
        _ => (place, ""),
    };
    let mut vars = vec![("PGHOST", host.trim_matches(['[', ']'])), ("PGPORT", port), ("PGUSER", user), ("PGPASSWORD", password), ("PGDATABASE", database)];
    for (k, v) in params.split('&').filter_map(|p| p.split_once('=')) {
        match k {
            "sslmode" => vars.push(("PGSSLMODE", v)),
            "sslrootcert" => vars.push(("PGSSLROOTCERT", v)),
            "channel_binding" => vars.push(("PGCHANNELBINDING", v)),
            _ => {}
        }
    }
    // A + is a + here: only %XX is encoded in a URL's user, password and path.
    Some(vars.into_iter().map(|(k, v)| (k.to_string(), crate::mirador::decode(&v.replace('+', "%2B")))).collect())
}

/// The PostgreSQL connections a file's variables describe: DB_HOST and its companions with
/// any prefix (ALMA_DB_HOST), POSTGRES_*, libpq's own PG*, and *DATABASE_URL.
fn connections_in(vars: &[(String, String)], file: &Path, from: &str) -> Vec<Connection> {
    let get = |name: String| vars.iter().find(|(n, _)| *n == name).map(|(_, v)| v.clone()).filter(|v| !v.is_empty());
    let mut found: Vec<(String, Vec<(String, String)>)> = Vec::new();
    for (name, value) in vars {
        if name.ends_with("DATABASE_URL") {
            found.extend(parse_url(value).map(|v| (name.clone(), v)));
            continue;
        }
        let Some(prefix) = name.strip_suffix("HOST").filter(|_| !value.is_empty()) else { continue };
        let known = prefix == "PG" || ["DB_", "POSTGRES_", "PG_"].iter().any(|p| prefix.strip_suffix(p).is_some_and(|b| b.is_empty() || b.ends_with('_')));
        if !known {
            continue;
        }
        let one = |names: &[&str]| names.iter().find_map(|n| get(format!("{prefix}{n}"))).unwrap_or_default();
        let port = one(&["PORT"]);
        // Another engine's port: its DB_HOST isn't PostgreSQL's.
        if ["3306", "1433", "1521", "27017"].contains(&port.as_str()) {
            continue;
        }
        found.push((prefix.trim_end_matches('_').to_string(), [
            ("PGHOST", value.clone()), ("PGPORT", port), ("PGUSER", one(&["USER", "USERNAME"])),
            ("PGPASSWORD", one(&["PASSWORD", "PASS", "PWD"])), ("PGDATABASE", one(&["NAME", "DATABASE", "DBNAME", "DB"])),
            ("PGSSLMODE", one(&["SSLMODE"])), ("PGSSLROOTCERT", one(&["SSLROOTCERT"])),
        ].map(|(k, v)| (k.to_string(), v)).to_vec()));
    }
    found.into_iter().map(|(name, vars)| Connection {
        id: format!("{:016x}", crate::mirador::fnv(format!("{}|{name}", file.display()).as_bytes())), name, from: from.to_string(), vars,
    }).collect()
}

/// The project's connections: the nearest folder, from `dir` up, whose .env or .Renviron has
/// one, then your own ~/.Renviron, which R reads too.
fn connections(dir: &Path) -> Vec<Connection> {
    let read = |file: PathBuf, from: &str| std::fs::read_to_string(&file).map(|t| connections_in(&parse_env(&t), &file, from)).unwrap_or_default();
    let home = env::home();
    let mut out: Vec<Connection> = Vec::new();
    for folder in dir.ancestors().take_while(|d| *d != home && d.parent().is_some()) {
        out = [".env", ".Renviron"].iter().flat_map(|f| read(folder.join(f), f)).collect();
        if !out.is_empty() {
            break;
        }
    }
    for c in read(home.join(".Renviron"), "~/.Renviron") {
        out.push(c);
    }
    let mut seen: Vec<Vec<(String, String)>> = Vec::new();
    out.retain(|c| !seen.contains(&c.vars) && { seen.push(c.vars.clone()); true });
    out
}

// --------------------------------------------------------------------------- one DuckDB per database

struct Attached {
    session: Session,
    /// The views whose rows this DuckDB holds (KEPT_ROWS), and whether there were more.
    kept: HashMap<String, bool>,
    used: Instant,
}

struct Database {
    connection: Connection,
    /// Its name on the server, which finds its queries to cancel them.
    app: String,
    open: Mutex<Option<Attached>>,
    pid: AtomicU32,
    /// Behind a pooler, where a session's settings don't hold from one query to the next.
    pooled: AtomicBool,
}

enum Source {
    Table { schema: String, name: String, key: Vec<String>, required: HashSet<String>, estimate: f64 },
    Sql(String),
}

/// What the page looks at: a table, or what a query you wrote returned.
struct View {
    id: String,
    database: Arc<Database>,
    source: Source,
    columns: Mutex<Value>,
}

static KNOWN: Mutex<Vec<Connection>> = Mutex::new(Vec::new());
static DATABASES: Mutex<Vec<Arc<Database>>> = Mutex::new(Vec::new());
static VIEWS: Mutex<Vec<Arc<View>>> = Mutex::new(Vec::new());
/// What `corral mirador --database` or `--files` was asked for last: the folder, the tab,
/// and how many times one was.
static OPENED: Mutex<(Option<PathBuf>, &str, u32)> = Mutex::new((None, "database", 0));
static PAGE_SEEN: Mutex<Option<Instant>> = Mutex::new(None);

/// A page is open: its databases stay open too.
pub(crate) fn page_seen() {
    *lock(&PAGE_SEEN) = Some(Instant::now());
}

/// The folder whose project the page shows: the one the palette opened it from, else the
/// session's. `own`: the session's anyway, once you choose one in the page.
pub(crate) fn asked_dir(session: &str, own: bool) -> Option<PathBuf> {
    let asked = lock(&OPENED).0.clone().filter(|_| !own);
    asked.or_else(|| session_dir(session).ok().and_then(|d| env::read_json(&d.join("meta.json")).get("cwd").str().map(PathBuf::from)))
}

/// For the page's state: it goes to that tab when `seq` changes.
pub(crate) fn opened() -> Value {
    let o = lock(&OPENED);
    obj(vec![("dir", o.0.as_ref().map(|d| Value::from(d.to_string_lossy().to_string())).unwrap_or(Value::Null)), ("tab", o.1.into()), ("seq", (o.2 as f64).into())])
}

fn cancelled() -> String {
    tr("cancelled", "cancelada").into()
}

/// What PostgreSQL said, without DuckDB's words around it.
fn reason(error: &str) -> String {
    let e = error.split("\n\nLINE 1: ").next().unwrap_or(error).trim();
    let e = e.split_once("ERROR:").map(|(_, e)| e).unwrap_or(e);
    let e = e.strip_prefix("IO Error: ").unwrap_or(e);
    let e = e.strip_prefix("Unable to connect to Postgres at \"\": ").unwrap_or(e);
    e.trim().to_string()
}

/// What to do about a DuckDB (one of the PATH, where Corral's own isn't) older than what
/// this tab takes from its postgres extension.
fn too_old(error: &str) -> Option<&'static str> {
    (error.contains("postgres_pin_connection") || error.contains("pg_pool_")).then(|| tr(
        "the Database tab needs DuckDB 2.0 or newer, and the one here is older: corral install brings it",
        "la pestaña Base de datos necesita DuckDB 2.0 o más nuevo, y el de aquí es anterior: corral install lo trae"))
}

/// Whether the connection was lost (the server restarted, the computer slept): worth one more try.
fn lost(error: &str) -> bool {
    ["server closed the connection", "terminating connection", "could not receive data from server", "could not send data to server", "connection not open", "SSL connection has been closed", "no connection to the server"]
        .iter().any(|s| error.contains(s))
}

/// What the server runs before each query on the connection Corral keeps: the session goes
/// back to how it started, read-only, and it fails unless it is. So a query that turned
/// read-only off (set_config) leaves nothing behind for the next one.
const GUARD: &str = "RESET ROLE; RESET ALL; SELECT ('0' || CASE current_setting('default_transaction_read_only') \
    WHEN 'on' THEN '' ELSE ' corral_not_read_only' END)::int";

impl Database {
    /// A query as DuckDB sends it to the server, whole. Over a network each turn counts: on a
    /// connection of its own with the GUARD it takes 5 (DuckDB's default takes 9: a check, a
    /// transaction and a DISCARD ALL around each query). A pooler may give each statement
    /// another connection, so there it goes in DuckDB's read-only transaction.
    /// Never `prepare := false`: the server would take several statements in one text.
    fn on_server(&self, sql: &str) -> String {
        let own = if self.pooled.load(Ordering::SeqCst) { String::new() } else {
            format!(", connection := getvariable('own'), preliminary_queries := [{}]", sql_lit(GUARD))
        };
        // Its name goes in the text too: a pooler forgets the connection's, and cancel looks for it.
        format!("FROM postgres_query('db', {}{own})", sql_lit(&format!("/* {} */ {sql}", self.app)))
    }

    fn variables(&self, app: &str, options: bool) -> Vec<(String, String)> {
        // Nothing of the connection comes from the environment Mirador started with.
        let mut vars: Vec<(String, String)> = ["PGHOSTADDR", "PGSERVICE", "PGSSLROOTCERT", "PGCHANNELBINDING", "PGOPTIONS"].map(|k| (k.to_string(), String::new())).to_vec();
        vars.extend(self.connection.vars.iter().cloned());
        vars.push(("PGAPPNAME".into(), app.into()));
        vars.push(("PGCONNECT_TIMEOUT".into(), "10".into()));
        if options {
            // synchronize_seqscans off: the pages of a table without a key come in the same order.
            vars.push(("PGOPTIONS".into(), "-c default_transaction_read_only=on -c synchronize_seqscans=off".into()));
        }
        vars
    }

    fn connect(&self, app: &str) -> Result<Session, String> {
        let attach = || {
            let pooled = self.pooled.load(Ordering::SeqCst);
            let mut s = Session::start(&self.variables(app, !pooled))?;
            let (check, own) = if pooled { ("", "") } else {
                ("SET pg_pool_health_check_query = ''; ", "; SET VARIABLE own = (SELECT postgres_pin_connection('db'))")
            };
            // Its extension is downloaded when you say so (/api/db/extension), never on its own.
            // The keepalives notice a network that went away (a VPN) while nothing was asked.
            // net: database
            let text = s.ask(&format!("SET autoinstall_known_extensions = false; LOAD postgres; {check}\
                ATTACH 'keepalives_idle=20 keepalives_interval=5 keepalives_count=3' AS db (TYPE postgres, READ_ONLY){own}"))?;
            if text.trim().is_empty() { Ok(s) } else { Err(too_old(text.trim()).unwrap_or(text.trim()).to_string()) }
        };
        // A pooler (pgbouncer) may refuse the options: the attach is read-only without them too.
        attach().or_else(|e| if e.contains("startup parameter") && !self.pooled.swap(true, Ordering::SeqCst) { attach() } else { Err(e) })
    }

    /// Ask the server to stop what this database runs, from a connection of its own.
    fn cancel(&self) {
        if let Ok(mut s) = self.connect("corral-cancel") {
            let _ = s.rows(&self.on_server(&format!(
                "SELECT count(pg_cancel_backend(pid)) FROM pg_stat_activity WHERE state = 'active' AND pid <> pg_backend_pid() \
                 AND (application_name = '{0}' OR query LIKE '%/* {0} */%')", self.app)));
        }
    }

    /// `work` with this database's DuckDB, one at a time. When the page hangs up, the query
    /// is cancelled on the server; a DuckDB that doesn't let go in 3 s is ended.
    fn run<T>(&self, open: Open, mut work: impl FnMut(&mut Attached) -> Result<T, String>) -> Result<T, String> {
        let mut slot = lock(&self.open);
        if !open() {
            return Err(cancelled()); // it hung up while another query ran
        }
        let gone = AtomicBool::new(false);
        let (done, wait) = mpsc::channel::<()>();
        std::thread::scope(|threads| {
            let gone = &gone;
            threads.spawn(move || {
                while wait.recv_timeout(Duration::from_millis(100)) == Err(mpsc::RecvTimeoutError::Timeout) {
                    if open() {
                        continue;
                    }
                    gone.store(true, Ordering::SeqCst);
                    self.cancel();
                    if wait.recv_timeout(Duration::from_secs(3)) == Err(mpsc::RecvTimeoutError::Timeout) {
                        env::kill(self.pid.load(Ordering::SeqCst) as i32, 9);
                    }
                    return;
                }
            });
            let mut result = Err(cancelled());
            for _ in 0..3 {
                result = (|| {
                    if slot.is_none() {
                        let session = self.connect(&self.app)?;
                        self.pid.store(session.pid(), Ordering::SeqCst);
                        *slot = Some(Attached { session, kept: HashMap::new(), used: Instant::now() });
                        close_when_idle();
                    }
                    let attached = slot.as_mut().filter(|_| !gone.load(Ordering::SeqCst)).ok_or_else(cancelled)?;
                    let result = work(attached);
                    attached.used = Instant::now();
                    result
                })();
                let ended = |e: &String| lost(e) || e == tr("DuckDB ended", "DuckDB terminó");
                match &result {
                    // A pooler that ignored the options: again, as one.
                    Err(e) if e.contains("corral_not_read_only") => self.pooled.store(true, Ordering::SeqCst),
                    // Arrays of several dimensions, which DuckDB only takes as text.
                    Err(e) if e.contains("pg_array_as_varchar=true") => {
                        let _ = slot.as_mut().map(|a| a.session.ask("SET pg_array_as_varchar = true"));
                        continue;
                    }
                    Err(e) if ended(e) => {}
                    _ => break,
                }
                self.pid.store(0, Ordering::SeqCst);
                *slot = None;
            }
            drop(done);
            result.map_err(|e| if gone.load(Ordering::SeqCst) { cancelled() } else { e })
        })
    }
}

/// The database of a connection the page names, open or not.
fn database(id: &str) -> Result<Arc<Database>, String> {
    let connection = lock(&KNOWN).iter().find(|c| c.id == id).cloned().ok_or(tr("unknown connection: open the tab again", "conexión desconocida: vuelve a abrir la pestaña"))?;
    let mut all = lock(&DATABASES);
    // The .env changed (another password, another server): a new one, with what it says now,
    // and the views of the old one go with it.
    if all.iter().any(|d| d.connection.id == id && d.connection != connection) {
        all.retain(|d| d.connection.id != id);
        lock(&VIEWS).retain(|v| v.database.connection.id != id);
    }
    if let Some(d) = all.iter().find(|d| d.connection.id == id) {
        return Ok(d.clone());
    }
    let d = Arc::new(Database { connection, app: format!("corral-{}", env::random_hex(6)), open: Mutex::new(None), pid: AtomicU32::new(0), pooled: AtomicBool::new(false) });
    all.push(d.clone());
    Ok(d)
}

/// A thread that closes the DuckDB of each database nobody uses, and ends with the last one.
fn close_when_idle() {
    static WATCHING: AtomicBool = AtomicBool::new(false);
    if WATCHING.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(|| loop {
        std::thread::sleep(Duration::from_secs(5));
        let no_page = lock(&PAGE_SEEN).is_none_or(|t| t.elapsed() > NO_PAGE);
        let limit = if no_page { NO_PAGE } else { IDLE };
        let all = lock(&DATABASES);
        // The database stays, for the views that ask it again: only its DuckDB closes.
        let open = all.iter().filter(|d| match d.open.try_lock() {
            Ok(mut slot) => {
                if slot.as_ref().is_some_and(|a| a.used.elapsed() >= limit) {
                    d.pid.store(0, Ordering::SeqCst); // its number may soon be another program's
                    *slot = None;
                }
                slot.is_some()
            }
            Err(_) => true, // a query runs
        }).count();
        if open == 0 {
            WATCHING.store(false, Ordering::SeqCst);
            return;
        }
    });
}

// --------------------------------------------------------------------------- what the page asks for

/// The server's tables the connection's user can read.
const TABLES: &str = "SELECT n.nspname::text AS schema, c.relname::text AS name, \
    CASE c.relkind WHEN 'v' THEN 'view' WHEN 'm' THEN 'view' ELSE 'table' END AS kind, \
    c.reltuples::float8 AS rows, left(obj_description(c.oid, 'pg_class'), 300) AS comment \
    FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
    WHERE c.relkind IN ('r', 'p', 'v', 'm', 'f') AND NOT c.relispartition \
    AND n.nspname <> 'information_schema' AND n.nspname !~ '^pg_' \
    AND has_schema_privilege(n.oid, 'USAGE') AND has_any_column_privilege(c.oid, 'SELECT') ORDER BY 1, 2";

/// The columns of those tables, with their types, for the page to suggest while you write.
const COLUMNS: &str = "SELECT n.nspname::text AS schema, c.relname::text AS name, \
    json_agg(a.attname ORDER BY a.attnum)::text AS columns, json_agg(format_type(a.atttypid, a.atttypmod) ORDER BY a.attnum)::text AS types \
    FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace JOIN pg_attribute a ON a.attrelid = c.oid AND a.attnum > 0 AND NOT a.attisdropped \
    WHERE c.relkind IN ('r', 'p', 'v', 'm', 'f') AND NOT c.relispartition \
    AND n.nspname <> 'information_schema' AND n.nspname !~ '^pg_' \
    AND has_schema_privilege(n.oid, 'USAGE') AND has_any_column_privilege(c.oid, 'SELECT') GROUP BY 1, 2 ORDER BY 1, 2";

fn tables(db: &Database, open: Open) -> Result<Value, String> {
    db.run(open, |a| a.session.rows(&db.on_server(TABLES)))
}

/// A table's key, its columns that are never empty, and about how many rows it has.
fn describe(db: &Database, schema: &str, name: &str, open: Open) -> Result<Source, String> {
    let table = sql_lit(&format!("{}.{}", sql_ident(schema), sql_ident(name)));
    let rows = db.run(open, |a| a.session.rows(&db.on_server(&format!(
        "SELECT a.attname::text AS name, a.attnotnull AS required, coalesce(array_position(i.indkey::int2[], a.attnum), -1) AS key, \
         c.reltuples::float8 AS estimate FROM pg_class c JOIN pg_attribute a ON a.attrelid = c.oid AND a.attnum > 0 AND NOT a.attisdropped \
         LEFT JOIN pg_index i ON i.indrelid = c.oid AND i.indisprimary WHERE c.oid = {table}::regclass ORDER BY a.attnum"))))?;
    let name_of = |r: &Value| r.get("name").str().unwrap_or("").to_string();
    let mut key: Vec<(i64, String)> = rows.arr().iter().filter_map(|r| r.get("key").num().filter(|k| *k >= 0.0).map(|k| (k as i64, name_of(r)))).collect();
    key.sort();
    Ok(Source::Table {
        schema: schema.into(), name: name.into(), key: key.into_iter().map(|(_, n)| n).collect(),
        required: rows.arr().iter().filter(|r| r.get("required") == &Value::Bool(true)).map(name_of).collect(),
        estimate: rows.arr().first().and_then(|r| r.get("estimate").num()).unwrap_or(-1.0),
    })
}

/// A filter's DuckDB SQL (table::translate) as PostgreSQL takes it, so the same filter keeps
/// the same rows in a dataset and in the server's table: `==` is `=`, a column goes quoted
/// with its own case (DuckDB finds it in any), `/` divides with decimals, and the functions
/// people use most go by PostgreSQL's names. What has no equivalent goes as it is, and the server says it doesn't know it.
fn for_postgres(sql: &str, columns: &[(String, String)]) -> String {
    translated(sql, columns, 0)
}

/// `depth`: how many calls this one is an argument of. Nobody writes 50, and each level
/// takes stack: what is deeper goes as it is.
fn translated(sql: &str, columns: &[(String, String)], depth: usize) -> String {
    if depth > 50 {
        return sql.to_string();
    }
    let chars: Vec<char> = sql.chars().collect();
    let word = |c: char| c.is_alphanumeric() || c == '_';
    // Where the text or the name that starts at `i` ends, its doubled quotes included.
    let quoted = |i: usize| {
        let mut j = i + 1;
        while j < chars.len() {
            if chars[j] == chars[i] {
                if chars.get(j + 1) != Some(&chars[i]) {
                    return j + 1;
                }
                j += 1;
            }
            j += 1;
        }
        chars.len()
    };
    // Where the comment that starts at `i` ends, if one does: PostgreSQL's nest.
    let comment = |i: usize| -> Option<usize> {
        let two = |j: usize| (chars.get(j).copied(), chars.get(j + 1).copied());
        match two(i) {
            (Some('-'), Some('-')) => Some(chars[i..].iter().position(|&c| c == '\n').map_or(chars.len(), |p| i + p)),
            (Some('/'), Some('*')) => {
                let (mut j, mut open) = (i, 0);
                while j < chars.len() {
                    match two(j) {
                        (Some('/'), Some('*')) => (open, j) = (open + 1, j + 2),
                        (Some('*'), Some('/')) => {
                            (open, j) = (open - 1, j + 2);
                            if open == 0 {
                                return Some(j);
                            }
                        }
                        _ => j += 1,
                    }
                }
                Some(chars.len())
            }
            _ => None,
        }
    };
    // Where the number that starts at `i` ends: 5, 1.5, 1e-3.
    let number = |i: usize| {
        let digit = |j: usize| chars.get(j).is_some_and(char::is_ascii_digit);
        let (mut j, mut dot) = (i, false);
        while j < chars.len() {
            match chars[j] {
                '.' if !dot => dot = true,
                '+' | '-' if matches!(chars[j - 1], 'e' | 'E') && digit(j + 1) => {}
                c if word(c) => {}
                _ => break,
            }
            j += 1;
        }
        j
    };
    let text = |from: usize, to: usize| chars[from..to].iter().collect::<String>();
    // The arguments of the call whose ( is at `i`, and where it ends.
    let arguments = |i: usize| -> Option<(Vec<String>, usize)> {
        let (mut depth, mut from, mut j, mut out) = (0, i + 1, i, Vec::new());
        while j < chars.len() {
            if let Some(end) = comment(j) {
                j = end;
                continue;
            }
            match chars[j] {
                '\'' | '"' => {
                    j = quoted(j);
                    continue;
                }
                '(' | '[' => depth += 1,
                ')' | ']' => {
                    depth -= 1;
                    if depth == 0 {
                        out.push(text(from, j));
                        return Some((out, j + 1));
                    }
                }
                ',' if depth == 1 => {
                    out.push(text(from, j));
                    from = j + 1;
                }
                _ => {}
            }
            j += 1;
        }
        None
    };
    let (mut out, mut i) = (String::new(), 0);
    while i < chars.len() {
        let (c, next) = (chars[i], chars.get(i + 1).copied());
        if c == '\'' || c == '"' {
            let end = quoted(i);
            out += &text(i, end);
            i = end;
        } else if let Some(end) = comment(i) {
            out += &text(i, end);
            i = end;
        } else if c.is_ascii_digit() || c == '.' && next.is_some_and(|n| n.is_ascii_digit()) {
            let end = number(i);
            out += &text(i, end);
            i = end;
        } else if word(c) {
            let end = chars[i..].iter().position(|&x| !word(x)).map(|p| i + p).unwrap_or(chars.len());
            let name = text(i, end);
            i = end;
            if chars.get(end) == Some(&'(') {
                if let Some((args, after)) = arguments(end) {
                    let args: Vec<String> = args.iter().map(|a| translated(a.trim(), columns, depth + 1)).collect();
                    out += &function(&name.to_lowercase(), &args, columns).unwrap_or_else(|| format!("{name}({})", args.join(", ")));
                    i = after;
                } else {
                    out += &name;
                }
            } else if name == "DOUBLE" {
                out += "DOUBLE PRECISION";
            } else if ["and", "or", "not", "is", "in", "null", "true", "false", "like", "ilike", "between", "as"].contains(&name.to_lowercase().as_str()) {
                out += &name;
            } else {
                let lower = name.to_lowercase();
                let found = columns.iter().find(|(n, _)| *n == name).or_else(|| columns.iter().find(|(n, _)| n.to_lowercase() == lower));
                out += &found.map(|(n, _)| sql_ident(n)).unwrap_or(name);
            }
        } else if c == '=' && next == Some('=') {
            out.push('=');
            i += 2;
        } else if c == '/' && next == Some('/') {
            out += "//"; // PostgreSQL has none, and says so
            i += 2;
        } else if c == '/' {
            out.truncate(out.trim_end().len());
            out += "::float8 /";
            i += 1;
        } else {
            out.push(c);
            i += 1;
        }
    }
    out
}

/// A call of DuckDB's that PostgreSQL has by another name, or doesn't have.
fn function(name: &str, args: &[String], columns: &[(String, String)]) -> Option<String> {
    let part = |p: &str| (args.len() == 1).then(|| format!("date_part('{p}', {})", args[0]));
    match (name, args) {
        ("isnan", [x]) => Some(format!("(({x})::text = 'NaN')")),
        ("isinf", [x]) => Some(format!("(lower(({x})::text) IN ('infinity', '-infinity'))")),
        ("isfinite", [x]) => Some(format!("(lower(({x})::text) NOT IN ('nan', 'infinity', '-infinity'))")),
        ("year" | "month" | "day" | "quarter" | "week" | "hour" | "minute", _) => part(name),
        ("dayofweek" | "weekday", _) => part("dow"),
        ("isodow", _) => part("isodow"),
        ("dayofyear", _) => part("doy"),
        ("today", [none]) if none.is_empty() => Some("current_date".into()),
        ("contains", [x, y]) => Some(format!("(strpos({x}, {y}) > 0)")),
        ("starts_with" | "prefix", [x, y]) => Some(format!("(left({x}, length({y})) = {y})")),
        ("ends_with" | "suffix", [x, y]) => Some(format!("(right({x}, length({y})) = {y})")),
        ("regexp_matches", [x, y]) => Some(format!("(({x}) ~ {y})")),
        ("round", [x, n]) => Some(format!("round(({x})::numeric, {n})")),
        ("len" | "length", [x]) => {
            let list = columns.iter().any(|(n, ty)| sql_ident(n) == *x && ty.ends_with(']'));
            Some(format!("{}({x})", if list { "cardinality" } else { "length" }))
        }
        _ => None,
    }
}

/// The rows with a cell's value (the `=` key): PostgreSQL reads the text as the column's own
/// type, so an index on it is used and a time compares as a time.
fn equal_on_server(name: &str, value: &Value) -> String {
    fn element(v: &Value) -> String {
        match v {
            Value::Null => "NULL".into(),
            Value::Arr(items) => format!("{{{}}}", items.iter().map(element).collect::<Vec<_>>().join(",")),
            other => format!("\"{}\"", plain(other).replace('\\', "\\\\").replace('"', "\\\"")),
        }
    }
    fn plain(v: &Value) -> String {
        match v {
            Value::Str(s) => s.clone(),
            other => other.to_json(),
        }
    }
    match value {
        Value::Null => format!("{} IS NULL", sql_ident(name)),
        Value::Arr(_) => format!("{} = {}", sql_ident(name), sql_lit(&element(value))),
        other => format!("{} = {}", sql_ident(name), sql_lit(&match plain(other).as_str() {
            "Inf" => "Infinity".to_string(),
            "-Inf" => "-Infinity".to_string(),
            text => text.to_string(),
        })),
    }
}

fn names(columns: &Value) -> Vec<String> {
    columns.arr().iter().map(|c| c.get("name").str().unwrap_or("").to_string()).collect()
}

/// The columns of a table DuckDB holds, as the page takes them.
fn columns_of(a: &mut Attached, table: &str) -> Result<Value, String> {
    let rows = a.session.rows(&format!("SELECT column_name, column_type FROM (DESCRIBE {table})"))?;
    Ok(Value::Arr(rows.arr().iter().map(|c| {
        let name = c.get("column_name").str().unwrap_or("");
        obj(vec![("name", name.into()), ("type", c.get("column_type").clone()), ("ref", table::filter_name(name).into())])
    }).collect()))
}

/// What the page gets of each column: an integer beyond 2^53 whole, as text (JSON's numbers
/// would round it), and a very long text cut.
fn shown_columns(columns: &Value) -> String {
    columns.arr().iter().map(|c| {
        let name = sql_ident(c.get("name").str().unwrap_or(""));
        match c.get("type").str().unwrap_or("") {
            "BIGINT" | "HUGEINT" | "UBIGINT" | "UHUGEINT" => format!("CAST({name} AS VARCHAR) AS {name}"),
            "VARCHAR" => format!("CASE WHEN length({name}) > {LONG_TEXT} THEN left({name}, {LONG_TEXT}) || '…' ELSE {name} END AS {name}"),
            _ => name,
        }
    }).collect::<Vec<_>>().join(", ")
}

impl View {
    fn kept_name(&self) -> String {
        format!("kept_{}", self.id)
    }

    /// The columns, asked for once: a table's from the server without any of its rows.
    fn columns(&self, open: Open) -> Result<Value, String> {
        let known = lock(&self.columns).clone();
        if !known.is_null() {
            return Ok(known);
        }
        let columns = self.database.run(open, |a| match &self.source {
            Source::Sql(_) => {
                self.keep(a)?;
                columns_of(a, &self.kept_name())
            }
            Source::Table { .. } => {
                // DESCRIBE of the query itself: only its shape is asked for.
                columns_of(a, &self.database.on_server(&self.server_sql(&[], "", &[], "", false)))
            }
        })?;
        *lock(&self.columns) = columns.clone();
        Ok(columns)
    }

    /// Bring the rows of the query you wrote, once: the first KEPT_ROWS.
    fn keep(&self, a: &mut Attached) -> Result<(), String> {
        let Source::Sql(sql) = &self.source else { return Ok(()) };
        if a.kept.contains_key(&self.id) {
            return Ok(());
        }
        // Views the page forgot leave their rows.
        let alive: HashSet<String> = lock(&VIEWS).iter().map(|v| v.id.clone()).collect();
        for id in a.kept.keys().filter(|k| !alive.contains(*k)).cloned().collect::<Vec<_>>() {
            a.session.ask(&format!("DROP TABLE IF EXISTS kept_{id}"))?;
            a.kept.remove(&id);
        }
        let name = self.kept_name();
        let text = a.session.ask(&format!("CREATE OR REPLACE TEMP TABLE {name} AS {}", self.database.on_server(&format!("{} LIMIT {}", wrapped(sql), KEPT_ROWS + 1))))?;
        // DuckDB says how many rows it made, or why it couldn't.
        if !text.trim().is_empty() && !text.trim_start().starts_with('[') {
            return Err(text.trim().to_string());
        }
        let count = a.session.rows(&format!("SELECT count(*) AS n FROM {name}"))?.arr().first().and_then(|r| r.get("n").num()).unwrap_or(0.0) as usize;
        if count > KEPT_ROWS {
            a.session.ask(&format!("DELETE FROM {name} WHERE rowid >= {KEPT_ROWS}"))?;
        }
        a.kept.insert(self.id.clone(), count > KEPT_ROWS);
        Ok(())
    }

    /// The table with its filters and its order, for the server. Without a sort, by its key,
    /// and with one, the key breaks the ties: a page never repeats a row of another.
    fn server_sql(&self, conditions: &[(String, String)], search: &str, columns: &[String], sort: &str, desc: bool) -> String {
        let Source::Table { schema, name, key, required, .. } = &self.source else { return String::new() };
        let mut order: Vec<String> = Vec::new();
        if columns.iter().any(|c| c == sort) {
            // NULLS LAST keeps PostgreSQL from reading an index backwards: only where a null can be.
            let nulls = if desc && !required.contains(sort) { " NULLS LAST" } else { "" };
            order.push(format!("{}{}{nulls}", sql_ident(sort), if desc { " DESC" } else { "" }));
        }
        order.extend(key.iter().filter(|k| *k != sort || order.is_empty()).map(|k| sql_ident(k)).collect::<Vec<_>>());
        let order = if order.is_empty() { String::new() } else { format!(" ORDER BY {}", order.join(", ")) };
        format!("SELECT * FROM {}.{}{}{order}", sql_ident(schema), sql_ident(name), table::where_sql(conditions, search, columns))
    }

    /// The filters the page sent, as DuckDB takes them, or the server for its own tables.
    fn conditions(&self, q: &Query, columns: &Value) -> Result<Vec<(String, String)>, String> {
        let mut out = conditions(q, columns)?;
        if matches!(self.source, Source::Table { .. }) {
            let columns: Vec<(String, String)> = columns.arr().iter()
                .map(|c| (c.get("name").str().unwrap_or("").to_string(), c.get("type").str().unwrap_or("").to_string())).collect();
            let sent = q.get("filters").and_then(|f| crate::json::parse(f).ok()).unwrap_or(Value::Null);
            for (c, f) in out.iter_mut().zip(sent.arr()) {
                c.1 = match f.get("eq").str() {
                    Some(name) => equal_on_server(name, f.get("value")),
                    None => for_postgres(&c.1, &columns),
                };
            }
        }
        Ok(out)
    }

    /// A page of rows, as Mirador's tables give them. `more`: whether there are rows after it.
    fn rows(&self, q: &Query, open: Open) -> Result<Value, Value> {
        self.page(q, open).map_err(|e| {
            let filters = q.get("filters").and_then(|f| crate::json::parse(f).ok()).map_or(0, |f| f.arr().len());
            // Without its columns the query itself failed; with them, a filter did: the newest is the
            // usual suspect. It says so as a dataset's does.
            let refused = matches!(self.source, Source::Sql(_)) || e.contains("ERROR:");
            if filters == 0 || lock(&self.columns).is_null() || !refused || lost(&e) || e == cancelled() {
                return failed(e);
            }
            obj(vec![("error", table::invalid_filter(&reason(&e)).into()), ("bad", ((filters - 1) as f64).into())])
        })
    }

    /// The first page of a table just opened: one query, whose rows say the columns.
    fn first_page(&self, limit: usize, open: Open) -> Result<Value, String> {
        let (columns, rows) = self.database.run(open, |a| {
            let sql = self.database.on_server(&format!("{} LIMIT {}", self.server_sql(&[], "", &[], "", false), limit + 1));
            let text = a.session.ask(&format!("CREATE OR REPLACE TEMP TABLE first_page AS {sql}"))?;
            if !text.trim().is_empty() && !text.trim_start().starts_with('[') {
                return Err(text.trim().to_string());
            }
            let columns = columns_of(a, "first_page")?;
            let rows = a.session.rows(&format!("SELECT {} FROM first_page", shown_columns(&columns)))?;
            Ok((columns, rows))
        })?;
        *lock(&self.columns) = columns;
        Ok(rows)
    }

    fn page(&self, q: &Query, open: Open) -> Result<Value, String> {
        let whole = |k: &str, d: usize| q.get(k).and_then(|v| v.parse::<usize>().ok()).unwrap_or(d);
        let (offset, limit) = (whole("offset", 0), whole("limit", 200).clamp(1, 500));
        let text = |k: &str| q.get(k).map(String::as_str).unwrap_or("");
        let plain = offset == 0 && ["sort", "q"].iter().all(|k| text(k).is_empty()) && matches!(text("filters"), "" | "[]");
        let new = plain && matches!(self.source, Source::Table { .. }) && lock(&self.columns).is_null();
        let mut first = if new { Some(self.first_page(limit, open)?) } else { None };
        let columns = self.columns(open)?;
        let names = names(&columns);
        let conds = self.conditions(q, &columns)?;
        let (sort, desc) = (text("sort"), text("desc") == "1");
        let shown = shown_columns(&columns);
        let mut reply = vec![("columns", columns.clone()), ("offset", (offset as f64).into()),
                             ("conditions", Value::Arr(conds.iter().map(|(label, _)| label.as_str().into()).collect()))];
        let mut rows = match &self.source {
            Source::Table { estimate, .. } => {
                let sql = format!("{} LIMIT {} OFFSET {offset}", self.server_sql(&conds, text("q"), &names, sort, desc), limit + 1);
                if *estimate >= 0.0 {
                    reply.push(("estimate", (*estimate).into()));
                }
                match first.take() {
                    Some(rows) => rows,
                    None => self.database.run(open, |a| a.session.rows(&format!("SELECT {shown} FROM ({})", self.database.on_server(&sql))))?,
                }
            }
            Source::Sql(_) => {
                let where_ = table::where_sql(&conds, text("q"), &names);
                let order = if names.iter().any(|n| n == sort) { table::order_sql(sort, desc) } else { String::new() };
                let kept = self.kept_name();
                let (rows, all, total, cut) = self.database.run(open, |a| {
                    self.keep(a)?;
                    let mut count = |where_: &str| a.session.rows(&format!("SELECT count(*) AS n FROM {kept}{where_}")).map(|r| r.arr().first().map(|r| r.get("n").clone()).unwrap_or(Value::Null));
                    let (all, total) = (count("")?, count(&where_)?);
                    let rows = a.session.rows(&format!("SELECT {shown} FROM {kept}{where_}{order} LIMIT {} OFFSET {offset}", limit + 1))?;
                    Ok((rows, all, total, a.kept.get(&self.id).copied().unwrap_or(false)))
                })?;
                reply.extend([("all", all), ("total", total), ("cut", cut.into())]);
                rows
            }
        };
        if let Value::Arr(items) = &mut rows {
            reply.push(("more", (items.len() > limit).into()));
            items.truncate(limit);
        }
        reply.push(("rows", table::nonfinite_as_text(rows)));
        Ok(obj(reply))
    }

    /// DuckDB's summary of the rows a query brought, or of a table's first KEPT_ROWS.
    fn summary(&self, open: Open) -> Result<Value, String> {
        self.database.run(open, |a| {
            self.keep(a)?;
            let source = match &self.source {
                Source::Sql(_) => self.kept_name(),
                Source::Table { .. } => format!("({})", self.database.on_server(&format!("{} LIMIT {KEPT_ROWS}", self.server_sql(&[], "", &[], "", false)))),
            };
            let rows = a.session.rows(&format!("SUMMARIZE SELECT * FROM {source}"))?;
            let cut = match &self.source {
                Source::Sql(_) => a.kept.get(&self.id).copied().unwrap_or(false),
                Source::Table { .. } => rows.arr().iter().any(|r| r.get("count").num() == Some(KEPT_ROWS as f64)),
            };
            Ok(obj(vec![("columns", table::summary_as_text(&rows)), ("first", if cut { (KEPT_ROWS as f64).into() } else { Value::Null })]))
        })
    }

    /// Every row, with the page's filters and order, into the console's session as `name`:
    /// a parquet file in the session's folder, which goes away with it, read by corral_sql().
    fn send(&self, q: &Query, session: &str, name: &str, open: Open) -> Result<Value, String> {
        if !name.starts_with(|c: char| c.is_ascii_alphabetic()) || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err(tr("a name has letters, numbers and _, and starts with a letter", "un nombre lleva letras, números y _, y empieza con una letra").into());
        }
        let dir = session_dir(session)?;
        let meta = env::read_json(&dir.join("meta.json"));
        let pane = meta.get("pane_id").str().ok_or(tr("open the console in herdr first", "abre primero la consola en herdr"))?;
        let columns = self.columns(open)?;
        let names = names(&columns);
        let conds = self.conditions(q, &columns)?;
        let text = |k: &str| q.get(k).map(String::as_str).unwrap_or("");
        let (sort, desc) = (text("sort"), text("desc") == "1");
        // What the server is asked, and what goes around it here.
        let (asked, around, said) = match &self.source {
            Source::Table { .. } => {
                let sql = self.server_sql(&conds, text("q"), &names, sort, desc);
                (sql.clone(), String::new(), sql)
            }
            Source::Sql(sql) => {
                let order = if names.iter().any(|n| n == sort) { table::order_sql(sort, desc) } else { String::new() };
                (wrapped(sql), format!("{}{order}", table::where_sql(&conds, text("q"), &names)), sql.clone())
            }
        };
        let file = dir.join(format!("db-{}.parquet", env::random_hex(4)));
        let path = sql_lit(&file.to_string_lossy());
        let count = self.database.run(open, |a| {
            let text = a.session.ask(&format!("COPY (SELECT * FROM ({}){around}) TO {path} (FORMAT parquet, COMPRESSION zstd)", self.database.on_server(&asked)))?;
            if !text.trim().is_empty() && !text.trim_start().starts_with('[') {
                return Err(text.trim().to_string());
            }
            a.session.rows(&format!("SELECT count(*) AS n FROM {path}"))
        });
        let count = count.inspect_err(|_| {
            let _ = std::fs::remove_file(&file);
        })?;
        private(&file);
        let lang = meta.get("lang").str().unwrap_or("r");
        // Where it came from, on one line and without control characters: it goes to a terminal.
        let said: String = said.split_whitespace().collect::<Vec<_>>().join(" ").chars().filter(|c| !c.is_control()).take(300).collect();
        let code = format!("# {}: {said}\n{}", self.database.connection.name,
                           crate::console::sql_call(lang, &format!("-- name: {name}\nFROM {path}")));
        if crate::console::is_jupyter(pane, lang) {
            crate::herdr::send_text(pane, &format!("\x1b[200~{code}\x1b[201~\r"))?;
        } else {
            crate::herdr::send_text(pane, &format!("{code}\r"))?;
        }
        Ok(obj(vec![("rows", count.arr().first().map(|r| r.get("n").clone()).unwrap_or(Value::Null)), ("lang", lang.into())]))
    }
}

/// Only for you, as the rest of the session's folder.
fn private(file: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o600));
}

/// What you wrote, as a subquery: only something that returns rows fits there. The line
/// break ends a comment on its last line.
fn wrapped(sql: &str) -> String {
    format!("SELECT * FROM (\n{sql}\n) AS corral_query")
}

/// The page asks for it anew on its own (need: view): Mirador restarted, or let it go.
const FORGOTTEN: &str = "view not kept";

fn view(id: &str) -> Result<Arc<View>, String> {
    lock(&VIEWS).iter().find(|v| v.id == id).cloned().ok_or(FORGOTTEN.into())
}

fn new_view(database: Arc<Database>, source: Source) -> Value {
    let v = Arc::new(View { id: env::random_hex(6), database, source, columns: Mutex::new(Value::Null) });
    let mut all = lock(&VIEWS);
    all.push(v.clone());
    let extra = all.len().saturating_sub(VIEWS_KEPT);
    all.drain(..extra);
    obj(vec![("id", v.id.as_str().into())])
}

/// An error as the page takes it; `need` when what is missing is DuckDB's extension.
fn failed(e: String) -> Value {
    // net: text
    if e.contains("INSTALL postgres") {
        return obj(vec![("error", tr("DuckDB needs its postgres extension", "DuckDB necesita su extensión postgres").into()), ("need", "extension".into())]);
    }
    if e == FORGOTTEN {
        return obj(vec![("error", tr("Mirador no longer has it: run it again", "Mirador ya no la tiene: vuelve a ejecutarla").into()), ("need", "view".into())]);
    }
    obj(vec![("error", reason(&e).into())])
}

/// GET /api/db/…
pub(crate) fn get(path: &str, q: &Query, open: Open) -> Result<Value, Value> {
    page_seen();
    let arg = |k: &str| q.get(k).map(String::as_str).unwrap_or("");
    match path {
        "connections" => {
            let dir = asked_dir(arg("session"), false);
            let found = dir.as_deref().map(connections).unwrap_or_default();
            let mut known = lock(&KNOWN);
            known.retain(|k| !found.iter().any(|c| c.id == k.id));
            known.extend(found.iter().cloned());
            Ok(obj(vec![("dir", dir.map(|d| Value::from(d.to_string_lossy().to_string())).unwrap_or(Value::Null)),
                        ("connections", Value::Arr(found.iter().map(Connection::shown).collect()))]))
        }
        "tables" => database(arg("connection")).and_then(|d| tables(&d, open)).map(|t| obj(vec![("tables", t)])).map_err(failed),
        "columns" => database(arg("connection")).and_then(|d| d.run(open, |a| a.session.rows(&d.on_server(COLUMNS)))).map(|mut t| {
            // The lists come as JSON's text: as arrays, what a table of yours has could turn them into another.
            if let Value::Arr(tables) = &mut t {
                for table in tables {
                    for k in ["columns", "types"] {
                        let list = table.get(k).str().and_then(|s| crate::json::parse(s).ok()).unwrap_or(Value::Arr(Vec::new()));
                        table.set(k, list);
                    }
                }
            }
            obj(vec![("tables", t)])
        }).map_err(failed),
        "rows" => view(arg("id")).map_err(failed).and_then(|v| v.rows(q, open)),
        "summary" => view(arg("id")).and_then(|v| v.summary(open)).map_err(failed),
        _ => Err(failed(tr("not found", "no encontrado").into())),
    }
}

/// POST /api/db/…
pub(crate) fn post(path: &str, body: &Value, open: Open) -> Result<Value, Value> {
    page_seen();
    let field = |k: &str| body.get(k).str().unwrap_or("");
    let ok = || obj(vec![("ok", true.into())]);
    match path {
        // corral mirador --database (or --files), from the folder you are in.
        "open" => {
            let mut o = lock(&OPENED);
            *o = (Some(PathBuf::from(field("dir"))).filter(|d| d.is_dir()), if field("tab") == "files" { "files" } else { "database" }, o.2 + 1);
            Ok(ok())
        }
        // net: database-extension
        "extension" => Session::start(&[]).and_then(|mut s| s.ask("INSTALL postgres"))
            .and_then(|t| if t.trim().is_empty() { Ok(ok()) } else { Err(t.trim().to_string()) }).map_err(failed),
        "table" => database(field("connection"))
            .and_then(|d| describe(&d, field("schema"), field("name"), open).map(|s| new_view(d, s))).map_err(failed),
        "sql" => {
            let sql = field("sql").trim().trim_end_matches(|c: char| c == ';' || c.is_whitespace());
            if sql.is_empty() || sql.contains('\0') {
                return Err(failed(tr("write a query first", "escribe primero una consulta").into()));
            }
            database(field("connection")).map(|d| new_view(d, Source::Sql(sql.into()))).map_err(failed)
        }
        "send" => {
            let q: Query = ["q", "filters", "sort", "desc"].iter().map(|k| (k.to_string(), field(k).to_string())).collect();
            view(field("id")).and_then(|v| v.send(&q, field("session"), field("name"), open)).map_err(failed)
        }
        _ => Err(failed(tr("not found", "no encontrado").into())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars(text: &str) -> Vec<Connection> {
        connections_in(&parse_env(text), Path::new("/p/.env"), ".env")
    }

    #[test]
    fn a_projects_env_is_read_as_dotenv_does() {
        let v = parse_env("\u{feff}# the clinic\nexport DB_HOST = db.local # inside\nDB_PASSWORD=\"not a #secret=\" # note\nX='it is'\nY=a#b\nDB_HOST=other\nnot a line\n");
        let get = |k: &str| v.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
        assert_eq!((get("DB_HOST"), get("DB_PASSWORD"), get("X"), get("Y")), (Some("other"), Some("not a #secret="), Some("it is"), Some("a#b")));
        assert_eq!(v.len(), 4);
    }

    #[test]
    fn connections_come_from_the_names_projects_use() {
        // Invented, with what a URL has to encode: %23 is # and %40 is @.
        let (user, password) = ("us%40er", "example%23+1");
        let found = vars(&format!("DB_HOST=h\nDB_PORT=5433\nDB_NAME=clinic\nDB_USER=u\nDB_PASSWORD=example\nALMA_DB_HOST=h2\nALMA_DB_DATABASE=alma\n\
                          PGHOST=h3\nPGDATABASE=d3\nPGSSLROOTCERT=/ca.pem\nPOSTGRES_HOST=h4\nPOSTGRES_DB=d4\nMAIL_HOST=smtp\nOLD_DB_HOST=m\nOLD_DB_PORT=3306\nEMPTY_DB_HOST=\n\
                          DATABASE_URL=postgresql+psycopg2://{user}:{password}@[::1]:6543/d%20b?sslmode=require&x=1\nCACHE_DATABASE_URL=mysql://h/d\n"));
        assert_eq!(found.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["DB", "ALMA_DB", "PG", "POSTGRES", "DATABASE_URL"]);
        let all = |c: &Connection| ["PGHOST", "PGPORT", "PGDATABASE", "PGUSER", "PGSSLMODE", "PGPASSWORD"].map(|k| c.var(k).to_string());
        assert_eq!(all(&found[0]), ["h", "5433", "clinic", "u", "", "example"]);
        assert_eq!((found[1].var("PGDATABASE"), found[2].var("PGDATABASE"), found[3].var("PGDATABASE")), ("alma", "d3", "d4"));
        assert_eq!(found[2].var("PGSSLROOTCERT"), "/ca.pem");
        assert_eq!(all(&found[4]), ["::1", "6543", "d b", "us@er", "require", "example#+1"]);
        // What the page gets names neither the user nor the password.
        let shown = found[4].shown().to_json();
        assert!(!shown.contains("us@er") && !shown.contains("example#+1"), "{shown}");
    }

    /// Mirador's own environment doesn't reach the connection: a PGPASSWORD or a service of
    /// the terminal it started from would send the project to another database.
    #[test]
    fn nothing_of_the_connection_comes_from_miradors_environment() {
        let d = Database { connection: vars("DB_HOST=h\nDB_NAME=d\n").remove(0), app: "corral-x".into(), open: Mutex::new(None), pid: AtomicU32::new(0), pooled: AtomicBool::new(false) };
        let v = d.variables("corral-x", true);
        for k in ["PGHOSTADDR", "PGSERVICE", "PGPORT", "PGUSER", "PGSSLMODE", "PGPASSWORD"] {
            assert_eq!(v.iter().rfind(|(n, _)| n == k).map(|(_, v)| v.as_str()), Some(""), "{k}");
        }
        assert!(v.iter().any(|(k, v)| k == "PGOPTIONS" && v.contains("default_transaction_read_only=on")));
    }

    #[test]
    fn filters_go_to_postgres_in_its_own_sql() {
        let cols: Vec<(String, String)> = [("Edad", "INTEGER"), ("region", "VARCHAR"), ("Two Words", "VARCHAR"), ("day", "DATE"), ("arr", "INTEGER[]"), ("x", "DOUBLE")]
            .map(|(n, t)| (n.to_string(), t.to_string())).to_vec();
        let names: Vec<String> = cols.iter().map(|(n, _)| n.clone()).collect();
        let sent = |text: &str| for_postgres(&table::translate(text, &names), &cols);
        assert_eq!(sent("Edad == 5 & region != \"a == b\""), "\"Edad\" = 5  AND  \"region\" != 'a == b'");
        assert_eq!(sent("Edad >= 5"), "\"Edad\" >= 5");
        assert_eq!(sent("`Two Words` == 'it''s Edad'"), "\"Two Words\" = 'it''s Edad'");
        assert_eq!(sent("Edad == Inf"), "\"Edad\" = CAST('Infinity' AS DOUBLE PRECISION)");
        // DuckDB finds a column in any case, and divides with decimals.
        assert_eq!(sent("edad / 7 > 1"), "\"Edad\"::float8 / 7 > 1");
        assert_eq!(sent("region ~ \"a.*\""), "\"region\" ~ 'a.*'");
        // Its functions, by PostgreSQL's names; a column called like one is still the column.
        assert_eq!(sent("year(day) == 2024 & day > \"2024-01-01\""), "date_part('year', \"day\") = 2024  AND  \"day\" > '2024-01-01'");
        assert_eq!(sent("is.nan(x)"), "((\"x\")::text = 'NaN')");
        assert_eq!(sent("len(arr) == 2 | len(region) == 2"), "cardinality(\"arr\") = 2  OR  length(\"region\") = 2");
        assert_eq!(sent("contains(region, \"a, (b\")"), "(strpos(\"region\", 'a, (b') > 0)");
        assert_eq!(sent("Edad // 7 == 1"), "\"Edad\" // 7 = 1");
        // A number is never a column, comments go whole, and a call it doesn't know, with its arguments.
        let cols: Vec<(String, String)> = [("amount", "DOUBLE"), ("5", "INTEGER"), ("note", "VARCHAR")].map(|(n, t)| (n.to_string(), t.to_string())).to_vec();
        let sent = |text: &str| for_postgres(text, &cols);
        assert_eq!(sent("amount > 1.5 AND \"5\" = 5 OR amount < .5 OR amount > 1e-5"), "\"amount\" > 1.5 AND \"5\" = 5 OR \"amount\" < .5 OR \"amount\" > 1e-5");
        assert_eq!(sent("amount > 0 /* note, /* 1/2 */ note) */"), "\"amount\" > 0 /* note, /* 1/2 */ note) */");
        assert_eq!(sent("amount > 0 -- note / 2"), "\"amount\" > 0 -- note / 2");
        assert_eq!(sent("amount /* a */ / 2 > 1"), "\"amount\" /* a */::float8 / 2 > 1");
        assert_eq!(sent("coalesce(NOTE, /* a, b) */ 'x,y') = 'z'"), "coalesce(\"note\", /* a, b) */ 'x,y') = 'z'");
        assert_eq!(sent("now() > '2024-01-01' AND amount IN(1,2)"), "now() > '2024-01-01' AND \"amount\" IN(1, 2)");
    }

    /// Calls inside calls take the time of their text: each level took twice the one before,
    /// so 30 of them held Mirador for minutes, and a very deep one would end its stack.
    #[test]
    fn a_filter_of_nested_calls_is_quick() {
        let cols = [("note".to_string(), "VARCHAR".to_string())];
        let nested = |n: usize| format!("{}note{}", "lower(".repeat(n), ")".repeat(n));
        let start = Instant::now();
        assert_eq!(for_postgres(&nested(40), &cols), nested(40).replace("note", "\"note\""));
        assert_eq!(for_postgres(&nested(20_000), &cols).len(), nested(20_000).len());
        assert!(start.elapsed() < Duration::from_secs(5), "{:?}", start.elapsed());
    }

    #[test]
    fn an_older_duckdb_is_told_apart() {
        assert!(too_old("Catalog Error: Scalar Function with name postgres_pin_connection does not exist!").is_some());
        assert!(too_old("Catalog Error: unrecognized configuration parameter \"pg_pool_health_check_query\"").is_some());
        assert!(too_old("connection refused").is_none());
    }

    #[test]
    fn a_cells_value_is_compared_as_the_columns_type() {
        let eq = |v: Value| equal_on_server("a b", &v);
        assert_eq!(eq(Value::Null), "\"a b\" IS NULL");
        assert_eq!(eq(5.5.into()), "\"a b\" = '5.5'");
        assert_eq!(eq("it's".into()), "\"a b\" = 'it''s'");
        assert_eq!(eq("-Inf".into()), "\"a b\" = '-Infinity'");
        assert_eq!(eq(Value::Arr(vec![1.0.into(), Value::Null, "x\"y".into()])), "\"a b\" = '{\"1\",NULL,\"x\\\"y\"}'");
    }

    /// Pages of a table never repeat a row: by its key, and the key breaks a sort's ties.
    #[test]
    fn a_table_is_ordered_by_its_key() {
        let d = Arc::new(Database { connection: vars("DB_HOST=h\n").remove(0), app: String::new(), open: Mutex::new(None), pid: AtomicU32::new(0), pooled: AtomicBool::new(false) });
        let v = |key: &[&str]| View {
            id: "x".into(), database: d.clone(), columns: Mutex::new(Value::Null),
            source: Source::Table { schema: "s".into(), name: "T".into(), key: key.iter().map(|k| k.to_string()).collect(), required: ["id".to_string()].into(), estimate: 0.0 },
        };
        let cols: Vec<String> = ["id", "day"].map(String::from).to_vec();
        let sql = |key: &[&str], sort: &str, desc: bool| v(key).server_sql(&[], "", &cols, sort, desc);
        assert_eq!(sql(&["id"], "", false), "SELECT * FROM \"s\".\"T\" ORDER BY \"id\"");
        assert_eq!(sql(&["id"], "day", true), "SELECT * FROM \"s\".\"T\" ORDER BY \"day\" DESC NULLS LAST, \"id\"");
        // Never null: PostgreSQL can read its index backwards.
        assert_eq!(sql(&["id"], "id", true), "SELECT * FROM \"s\".\"T\" ORDER BY \"id\" DESC");
        assert_eq!(sql(&[], "", false), "SELECT * FROM \"s\".\"T\"");
    }

    #[test]
    fn an_error_is_what_postgres_said() {
        assert_eq!(reason("Binder Error: Failed to prepare query: ERROR:  relation \"x\" does not exist\n\n\nLINE 1: FROM postgres_query('db', 'SELECT"), "relation \"x\" does not exist");
        assert_eq!(reason("IO Error: Unable to connect to Postgres at \"\": connection to server at \"h\" failed: timeout expired"), "connection to server at \"h\" failed: timeout expired");
        assert_eq!(failed("… Install it first using \"INSTALL postgres\".".into()).get("need").str(), Some("extension"));
    }
}
