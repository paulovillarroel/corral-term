//! The consoles. `corral _console <lang>` is what corral types in a console
//! pane: it clears the screen and becomes the console (Ark, plain R or
//! IPython). The rest finds a console, brings it into the layout's console
//! spot, starts it when it isn't there, and waits for its prompt.

use crate::env;
use crate::herdr;
use crate::i18n::tr;
use crate::json::{obj, Value};
use crate::layout;
use crate::send::main_tab;
use std::io::Write;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

pub fn label(lang: &str) -> String {
    format!("corral:{lang}")
}

pub fn lang_name(lang: &str) -> &'static str {
    if lang == "python" { "Python" } else { "R" }
}

/// The newest Ark under ~/.local/share/corral/ark (or corral config ark_bin).
pub fn ark_binary(cfg: &Value) -> Option<PathBuf> {
    if let Some(p) = cfg.get("ark_bin").str() {
        let p = PathBuf::from(p);
        if p.is_file() {
            return Some(p);
        }
    }
    newest_ark()
}

/// The newest Ark in Corral's own folder: the one the console runs without `ark_bin`.
pub fn newest_ark() -> Option<PathBuf> {
    let version = |p: &PathBuf| -> Vec<u64> {
        p.parent().and_then(|d| d.file_name()).and_then(|n| n.to_str()).unwrap_or("")
            .split('.').map(|x| x.parse().unwrap_or(0)).collect()
    };
    std::fs::read_dir(env::data_dir().join("ark")).ok()?
        .flatten().map(|e| e.path().join("ark")).filter(|p| p.is_file())
        .max_by_key(|p| version(p))
}

/// Ark's front end: Corral's own console, or jupyter-console (`ark_frontend: "jupyter"`).
pub fn jupyter_frontend(cfg: &Value) -> bool {
    cfg.get("ark_frontend").str() == Some("jupyter")
}

/// "ark" (the default when Ark is installed) or "r".
pub fn r_flavor(cfg: &Value) -> &'static str {
    let choice = cfg.get("r_console").str().unwrap_or("ark");
    let frontend = !jupyter_frontend(cfg) || env::which("jupyter-console").is_some();
    if choice == "ark" && frontend && ark_binary(cfg).is_some() && crate::versions::r_binary().is_ok() {
        "ark"
    } else {
        "r"
    }
}

pub fn run(args: &[String]) -> Result<(), String> {
    let lang = args.first().map(String::as_str).unwrap_or("r");
    if lang != "r" && lang != "python" {
        return Err(tr("usage: corral _console r|python", "uso: corral _console r|python").into());
    }
    env::remove_dead_sessions(); // what consoles that ended left behind
    crate::jobs::remove_old(); // and jobs of more than a day ago, with what they kept
    crate::excel::remove_old(); // and Excel sheets opened then
    env::trim_log(&env::state_dir().join("ark.log"));
    print!("\x1b[H\x1b[2J\x1b[3J"); // the command corral typed goes away
    let _ = std::io::stdout().flush();
    let cfg = env::config();

    let mut cmd = if lang == "python" {
        match cfg.get("python_console").str() {
            Some(custom) => shell(custom),
            None => {
                let here = std::env::current_dir().unwrap_or_else(|_| env::home());
                // net: python-console: uv fetches the Python and packages its cache lacks
                let mut c = Command::new("uv");
                c.arg("run").args(crate::versions::uv_python_args(&here));
                for p in PYTHON_PACKAGES {
                    c.args(["--with", p]);
                }
                c.args(["ipython", "--no-banner", "-i"]).arg(env::repo().join("py/startup.py"));
                // The sensitive profile: only what uv's cache has (corral install fills it).
                if crate::profile::local_only(Some(&here)) {
                    c.env("UV_OFFLINE", "1");
                }
                c
            }
        }
    } else {
        match cfg.get("r_console").str() {
            Some(custom) if custom != "ark" && custom != "r" => shell(custom),
            _ if r_flavor(&cfg) == "ark" && !jupyter_frontend(&cfg) => return crate::ark::run(),
            _ if r_flavor(&cfg) == "ark" => {
                let jupyter = kernelspec(&cfg)?;
                // The connection file goes where corral.R announces it, so
                // `corral _lsp r` can reach Ark's language server.
                // Private before Ark's sockets go in it: this process becomes
                // jupyter-console, so `corral`'s own check at the end never runs.
                env::make_private(&env::state_dir());
                let folder = env::state_dir().join("ark");
                let _ = std::fs::create_dir_all(&folder);
                env::remove_old(&folder, "json", 2 * 86400);
                let conn = folder.join(format!("kernel-{}.json", env::random_hex(4)));
                let mut c = Command::new("jupyter-console");
                c.args(["--kernel", "ark"])
                    .arg(format!("--ConnectionFileMixin.connection_file={}", conn.display()))
                    .arg("--ZMQTerminalInteractiveShell.banner=")
                    .env("CORRAL_ARK_CONNECTION", &conn)
                    .env("JUPYTER_PATH", &jupyter);
                // Unix sockets here too, as with Corral's own console: on TCP any user on
                // the machine could read Ark's output. Fixed ports, so the links that let
                // jupyter_client's names meet Ark's are known before it starts.
                // Never TCP: if there is nowhere private for the sockets, it doesn't start.
                crate::ark::remove_stale_sockets(&folder);
                let base = crate::ark::socket_base(&conn)?;
                crate::ark::link_for_jupyter(&base)?;
                c.arg("--ConnectionFileMixin.transport=ipc").arg(format!("--ConnectionFileMixin.ip={}", base.display()));
                for (port, n) in [("shell_port", 1), ("iopub_port", 2), ("stdin_port", 3), ("control_port", 4), ("hb_port", 5)] {
                    c.arg(format!("--ConnectionFileMixin.{port}={n}"));
                }
                c
            }
            _ => {
                let mut c = Command::new(crate::versions::r_binary()?);
                c.args(["--quiet", "--no-save"]);
                c
            }
        }
    };
    if lang == "r" {
        cmd.envs(r_profile_env());
    }
    let err = cmd.env("CORRAL", "1").exec();
    Err(trf!("could not open the console: {err}", "no pude abrir la consola: {err}"))
}

/// What loads Corral in an R console whatever profile the project has (renv's, for
/// one): R reads r/profile.R as its user profile, and that reads the profile R would
/// have read (yours in R_PROFILE_USER, kept here in CORRAL_R_PROFILE_USER; the
/// project's .Rprofile; or ~/.Rprofile) and then corral.R (CORRAL_R_FILE).
pub fn r_profile_env() -> Vec<(&'static str, String)> {
    let ours = env::repo().join("r/profile.R");
    let own = std::env::var("R_PROFILE_USER").ok().filter(|p| !p.is_empty() && std::path::Path::new(p) != ours);
    vec![
        ("R_PROFILE_USER", ours.display().to_string()),
        ("CORRAL_R_PROFILE_USER", own.unwrap_or_default()),
        ("CORRAL_R_FILE", env::repo().join("r/corral.R").display().to_string()),
    ]
}

fn shell(command: &str) -> Command {
    let mut c = Command::new("sh");
    c.args(["-c", command]);
    c
}

/// Corral's own kernel spec for Ark, for jupyter-console: R_HOME and R's
/// library path as the R script sets them. Your Jupyter setup stays as it is.
pub fn kernelspec(cfg: &Value) -> Result<PathBuf, String> {
    let ark = ark_binary(cfg).ok_or(tr("Ark is not installed (corral ark --install)", "Ark no está instalado (corral ark --install)"))?;
    crate::ark::r_env(&ark)?; // writes the spec, for the R Corral runs
    Ok(env::data_dir().join("jupyter"))
}

/// How to call this program from a pane: `corral` when that is this binary
/// on the PATH, else its full path.
pub fn program() -> String {
    let me = std::env::current_exe().ok().and_then(|p| p.canonicalize().ok());
    let on_path = env::which("corral").and_then(|p| p.canonicalize().ok());
    match &me {
        Some(m) if on_path.as_ref() != Some(m) => format!("'{}'", m.to_string_lossy().replace('\'', r"'\''")),
        _ => "corral".to_string(),
    }
}

/// SQL as a call in the console's language: corral_sql() runs it in that session,
/// on DuckDB (r/corral.R, py/corral_py.py). The SQL goes in a raw string, so the
/// console shows it as written: r"(…)" in R, with dashes when the SQL holds `)"`,
/// and r"""…""" in Python, or a plain string when the SQL holds `"""`.
pub fn sql_call(lang: &str, sql: &str) -> String {
    let sql = sql.trim();
    if lang == "python" {
        if !sql.contains("\"\"\"") {
            // A line break before the closing quotes when the SQL ends in a quote.
            let end = if sql.ends_with('"') { "\n" } else { "" };
            return format!("corral_sql(r\"\"\"{sql}{end}\"\"\")");
        }
        return format!("corral_sql({})", crate::json::Value::from(sql).to_json());
    }
    let mut dashes = String::new();
    while sql.contains(&format!("){dashes}\"")) {
        dashes.push('-');
    }
    format!("corral_sql(r\"{dashes}({sql}){dashes}\")")
}

/// SQL run in R on one of the session's DBI connections, by its name, as knitr runs a
/// document's {sql connection=db} chunk; None when the name can't name an object of the
/// session: a reserved word such as NULL is a value in R, and `...` or `..1` are arguments.
pub fn sql_call_on(sql: &str, connection: &str) -> Option<String> {
    const RESERVED: [&str; 20] = [
        "if", "else", "repeat", "while", "function", "for", "next", "break", "in", "TRUE", "FALSE", "NULL", "Inf",
        "NaN", "NA", "NA_integer_", "NA_real_", "NA_complex_", "NA_character_", "...",
    ];
    let mut chars = connection.chars();
    let starts = chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '.');
    let digit_after_dot = connection.starts_with('.') && connection[1..].starts_with(|c: char| c.is_ascii_digit());
    let dots = connection.strip_prefix("..").is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
    if !starts
        || digit_after_dot
        || dots
        || RESERVED.contains(&connection)
        || !chars.all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_')
    {
        return None;
    }
    let call = sql_call("r", sql);
    Some(format!("{}, con = {connection})", &call[..call.len() - 1]))
}

/// How a pane starts its console: `corral _console <lang>`.
/// What the Python console runs with, on top of the project's own packages (a
/// version the project pins wins): IPython; cloudpickle, which keeps functions
/// defined in the session in its checkpoints; pyarrow, so View() writes pandas
/// tables as parquet, six times faster than CSV and with their types; and duckdb,
/// for SQL in the session (corral_sql), imported only with the first query. The
/// installer puts them in uv's cache, so the first Python console starts at once.
pub const PYTHON_PACKAGES: [&str; 4] = ["ipython", "cloudpickle", "pyarrow", "duckdb"];

pub fn command(lang: &str) -> String {
    format!("{} _console {lang}", program())
}

/// The console pane for `lang`: this workspace first, then any.
pub fn find(lang: &str, ws: Option<&str>) -> Option<String> {
    let scopes: Vec<Option<&str>> = if ws.is_some() { vec![ws, None] } else { vec![None] };
    scopes.into_iter().find_map(|scope| {
        let panes = herdr::panes(scope).ok()?;
        herdr::labeled(&panes, &label(lang)).map(|p| herdr::pane_id(p).to_string())
    })
}

/// The console pane for `lang` and the Corral session in it.
pub fn session(lang: &str, ws: Option<&str>) -> Result<(String, Value), String> {
    session_of(lang, find(lang, ws))
}

/// The Corral session in `console` (the pane for `lang`, if there is one), or why not.
pub fn session_of(lang: &str, console: Option<String>) -> Result<(String, Value), String> {
    let Some(console) = console else {
        let label = label(lang);
        return Err(if lang == "python" {
            tr("no Python console: it opens on its own when Python code runs, or with ctrl+b y",
               "no hay consola de Python: se abre sola al ejecutar código de Python, o con ctrl+b y").into()
        } else {
            trf!("no {label} console in herdr; open one with ctrl+b a or mark one with ctrl+b m",
                 "no hay consola {label} en herdr; ábrela con ctrl+b a o márcala con ctrl+b m")
        });
    };
    match env::session_for(&console) {
        Some(s) => Ok((console, s)),
        None if lang == "python" => Err(trf!("the console {console} does not have Corral active (is IPython still starting?)",
                                             "la consola {console} no tiene Corral activo (¿IPython sigue arrancando?)")),
        None => Err(trf!("the console {console} does not have Corral active: open R with `CORRAL=1 R` or run corral_activate() in that R (ctrl+b m does it)",
                         "la consola {console} no tiene Corral activo: abre R con `CORRAL=1 R` o corre corral_activate() en ese R (ctrl+b m lo hace)")),
    }
}

/// The language of code that comes without one (`corral eval` and `corral run -e` without
/// `--lang`, and where SQL runs): the one of the console in view, or of the only one open.
/// With none open, the one a layout would start with in this folder. When herdr doesn't say
/// which are open, which isn't that none is, the one last in view. `panes`: what herdr said of
/// the workspace, so that whoever goes on to use its consoles looks once.
pub fn lang_here(ws: Option<&str>, panes: &Result<Vec<Value>, String>) -> &'static str {
    let start = || std::env::current_dir().map_or("r", |d| crate::workspace::start_lang(&d));
    match panes {
        Ok(panes) => lang_among(panes, || env::active_lang(ws, panes), start),
        Err(_) => match env::saved_lang(ws).as_deref() {
            Some("python") => "python",
            Some(_) => "r",
            None => start(),
        },
    }
}

fn lang_among(panes: &[Value], in_view: impl Fn() -> String, start: impl Fn() -> &'static str) -> &'static str {
    let open = |lang: &str| herdr::labeled(panes, &label(lang)).is_some();
    match (open("r"), open("python")) {
        (true, true) if in_view() == "python" => "python",
        (true, _) => "r",
        (false, true) => "python",
        (false, false) => start(),
    }
}

/// The session for this place: CORRAL_SESSION, the active console, the workspace, the newest.
pub fn pick_session() -> Option<Value> {
    let mut all = env::sessions();
    if all.is_empty() {
        return None;
    }
    if let Ok(wanted) = std::env::var("CORRAL_SESSION") {
        if let Some(s) = all.iter().find(|s| s.get("id").str() == Some(wanted.as_str())) {
            return Some(s.clone());
        }
    }
    if env::in_herdr() {
        let ws = env::current_workspace();
        let lang = herdr::panes(ws.as_deref()).map(|p| env::active_lang(ws.as_deref(), &p)).unwrap_or_else(|_| "r".into());
        if let Some(console) = find(&lang, ws.as_deref()) {
            if let Some(s) = all.iter().find(|s| s.get("pane_id").str() == Some(console.as_str())) {
                return Some(s.clone());
            }
        }
        let same: Vec<Value> = all.iter().filter(|s| ws.is_some() && s.get("workspace_id").str() == ws.as_deref()).cloned().collect();
        if !same.is_empty() {
            all = same;
        }
    }
    all.into_iter().max_by(|a, b| a.get("started").num().unwrap_or(0.0).total_cmp(&b.get("started").num().unwrap_or(0.0)))
}

pub fn last_line(pane: &str) -> String {
    let params = obj(vec![("pane_id", pane.into()), ("source", "visible".into()), ("format", "text".into())]);
    let text = herdr::call("pane.read", params).ok()
        .and_then(|r| r.get("read").get("text").str().map(String::from)).unwrap_or_default();
    text.lines().map(str::trim_end).filter(|l| !l.trim().is_empty()).last().unwrap_or("").to_string()
}

/// The newest file in `edir` whose name ends in one of `ends`.
fn newest(edir: &Path, ends: &[&str]) -> Option<PathBuf> {
    std::fs::read_dir(edir).ok()?.flatten()
        .filter(|e| e.file_name().to_str().is_some_and(|n| ends.iter().any(|x| n.ends_with(x))))
        .max_by_key(|e| e.metadata().and_then(|m| m.modified()).ok()).map(|e| e.path())
}

/// The output of an earlier `corral eval` request still running: its file is there, its
/// outcome is not yet.
fn eval_running(edir: &Path) -> Option<PathBuf> {
    newest(edir, &[".out"]).filter(|out| !out.with_extension("json").exists())
}

/// What an agent waits for before its request runs.
#[derive(Debug, PartialEq)]
enum Ahead {
    /// Another request, running for so many seconds, and its code.
    Running(f64, String),
    /// One that waits for the user's answer in a popup.
    Asking(String),
    /// Something else: what the user runs or typed there, or a request about to start.
    Other,
}

/// How much of a request's code the notice shows, in characters.
const CODE_SHOWN: usize = 80;

/// What is ahead, from what the requests leave in the session's `eval` folder.
fn ahead(edir: &Path) -> Ahead {
    let age = |p: &Path| p.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).map(|d| d.as_secs_f64());
    // Another agent's code: what a password's string says is left out, and so is what comes
    // after the first line that names a secret, whose value can be on the next one.
    let shown = |code: &str| {
        let code = code.trim();
        let (mut upto, mut more) = (code.len(), false);
        let mut at = 0;
        for line in code.split_inclusive('\n') {
            at += line.len();
            if crate::risk::is_secret_name(line) {
                (upto, more) = (at, at < code.len());
                break;
            }
        }
        let mut seen = crate::audit::one_line(&crate::review::hide_secrets(code[..upto].trim(), false));
        if more {
            seen.push_str(" …");
        }
        crate::term::clip(&seen, CODE_SHOWN)
    };
    let code_of = |rid: &Path| ["R", "py"].iter().find_map(|x| std::fs::read_to_string(rid.with_extension(x)).ok());
    if let Some(out) = eval_running(edir) {
        let code = code_of(&out).unwrap_or_default();
        // Written just before the code is typed in the console.
        return Ahead::Running(age(&out.with_extension("deadline")).unwrap_or(0.0), shown(&code));
    }
    let asks = newest(edir, &[".approve.json", ".review.json"])
        .filter(|p| !p.with_extension("decision").exists() && age(p).is_some_and(|s| s < crate::eval::APPROVAL_SECS as f64));
    match asks {
        // Its code only: a review's file has the result the user hasn't shared yet.
        Some(p) => Ahead::Asking(shown(&code_of(&p.with_extension("")).or_else(|| env::read_json(&p).get("code").str().map(String::from)).unwrap_or_default())),
        None => Ahead::Other,
    }
}

/// Why a request of an agent's waits, or didn't run: what the console of `lang` is busy
/// with, and since when.
pub fn busy_with(lang: &str, edir: &Path) -> String {
    let name = lang_name(lang);
    match ahead(edir) {
        Ahead::Running(s, code) => {
            let took = crate::jobs::lasted(s);
            trf!("the {name} console has been running another request for {took}: {code}", "la consola de {name} lleva {took} corriendo otra petición: {code}")
        }
        Ahead::Asking(code) => trf!("another request has the {name} console's turn and waits for the user's answer: {code}",
                                    "otra petición tiene el turno en la consola de {name} y espera la respuesta del usuario: {code}"),
        Ahead::Other => trf!("the {name} console is busy with something the user runs or typed there, or with a request about to start",
                             "la consola de {name} está ocupada con algo que el usuario corre o escribió ahí, o con una petición a punto de partir"),
    }
}

/// What an agent can do meanwhile.
pub const MEANWHILE: (&str, &str) = (
    "[corral] what can start from files needn't wait: corral run runs it apart. Only the user can interrupt the console (Ctrl+C in it).",
    "[corral] lo que puede partir de archivos no tiene que esperar: corral run lo corre aparte. Solo el usuario puede interrumpir la consola (Ctrl+C en ella).",
);

/// How long an agent's request waits before it says what for: most waits are over sooner.
pub const TELL_AFTER: Duration = Duration::from_secs(5);

/// Wait for an empty prompt (R's `>`, or `In [n]:` in IPython and Ark); refuse half-typed input.
/// With `edir`, the session's folder of requests, it says what it waits for.
pub fn wait_for_prompt(pane: &str, timeout: f64, lang: &str, edir: Option<&Path>) -> Result<(), String> {
    let start = Instant::now();
    let end = start + Duration::from_secs_f64(timeout);
    let mut told = false;
    loop {
        let line = last_line(pane);
        let (idle, half) = if let Some(rest) = line.strip_prefix("In [").and_then(|r| r.split_once("]:")).map(|(_, r)| r) {
            (rest.trim().is_empty(), !rest.trim().is_empty())
        } else if line.trim_start().starts_with("...:") || lang == "python" {
            (false, line.trim_start().starts_with("...:"))
        } else {
            (line.trim() == ">", line.starts_with('+') || (line.starts_with("> ") && !line[2..].trim().is_empty()))
        };
        if idle {
            return Ok(());
        }
        // An earlier request still running echoes its code like typed input: busy, not half-typed.
        let half = half && edir.is_none_or(|d| eval_running(d).is_none());
        if Instant::now() > end {
            let name = lang_name(lang);
            if !half && !told && edir.is_some() {
                eprintln!("{}", tr(MEANWHILE.0, MEANWHILE.1));
            }
            return Err(match edir {
                _ if half => tr("the console has a half-typed line; finish it or delete it and try again",
                                "la consola tiene una línea a medio escribir; termínala o bórrala y vuelve a intentar").into(),
                Some(d) => trf!("nothing ran (--wait-idle waits longer): {}", "no se ejecutó nada (--wait-idle espera más): {}", busy_with(lang, d)),
                None => trf!("the {name} console is busy; wait for it to finish or use --wait-idle",
                             "la consola de {name} está ocupada; espera a que termine o usa --wait-idle"),
            });
        }
        if let Some(d) = edir.filter(|_| !told && !half && start.elapsed() > TELL_AFTER) {
            told = true;
            eprintln!("[corral] {}\n{}", trf!("waiting: {}", "esperando: {}", busy_with(lang, d)), tr(MEANWHILE.0, MEANWHILE.1));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Is this console a Jupyter-style one (IPython, or R through Ark)?
pub fn is_jupyter(pane: &str, lang: &str) -> bool {
    if lang == "python" {
        return true;
    }
    match env::session_for(pane) {
        Some(s) => !s.get("ark_connection").is_null(),
        None => {
            let line = last_line(pane);
            line.starts_with("In [") || line.trim_start().starts_with("...:")
        }
    }
}

/// A new console pane: under `near`, or in the hidden tab.
fn start_pane(lang: &str, ws: Option<&str>, cwd: &str, near: Option<&str>) -> Result<String, String> {
    let pane = if let Some(near) = near {
        herdr::split(near, "down", Some(0.5), Some(cwd))?
    } else if let (_, Some(other)) = layout::hidden_tab(ws)? {
        herdr::split(&other, "right", None, Some(cwd))?
    } else {
        let mut args = vec!["tab", "create", "--label", layout::parking_tab(), "--cwd", cwd];
        if let Some(ws) = ws {
            args.extend(["--workspace", ws]);
        }
        herdr::cli(&args)?.get("root_pane").get("pane_id").str().map(String::from)
            .ok_or(tr("herdr did not create the tab", "herdr no creó la pestaña"))?
    };
    herdr::rename(&pane, &label(lang))?;
    herdr::start(&pane, &command(lang))?;
    Ok(pane)
}

/// Put `lang`'s console in the layout's console spot, starting it if needed.
/// The console it replaces goes to the hidden tab and keeps running. Returns
/// the pane (None only when `start` is false and there is none) and whether
/// it was just started.
pub fn show(lang: &str, start: bool) -> Result<(Option<String>, bool), String> {
    let ws = env::current_workspace();
    let panes = herdr::panes(ws.as_deref())?;
    let path = env::layout_file();
    let mut saved = env::read_json(&path);
    let key = env::ws_key(ws.as_deref());
    let mut state = saved.get(&key).clone();
    let current = env::active_lang(ws.as_deref(), &panes);
    let target = herdr::labeled(&panes, &label(lang)).map(|p| herdr::pane_id(p).to_string());
    let other = if current != lang { herdr::labeled(&panes, &label(&current)).cloned() } else { None };
    let main = main_tab(&panes);
    let visible = other.as_ref().filter(|o| main.as_deref() == Some(herdr::tab_id(o))).map(|o| herdr::pane_id(o).to_string());
    let focused = env::current_pane();
    let mut started = false;

    let target = match target {
        Some(t) => {
            if let (Some(v), Some(m)) = (&visible, &main) {
                layout::move_next_to(&t, m, v, 0.5)?;
                layout::park(v, ws.as_deref())?;
            }
            t
        }
        None if !start => return Ok((None, false)),
        None => {
            let project = other.as_ref()
                .and_then(|o| o.get("foreground_cwd").str().or_else(|| o.get("cwd").str()).map(String::from))
                .or_else(|| std::env::current_dir().ok().map(|d| d.to_string_lossy().into_owned()))
                .unwrap_or_else(|| ".".into());
            // Without a Corral layout, the new console just goes under the other one.
            let near = visible.clone().or_else(|| if main.is_none() { other.as_ref().map(|o| herdr::pane_id(o).to_string()) } else { None });
            let t = start_pane(lang, ws.as_deref(), &project, near.as_deref())?;
            started = true;
            if let Some(v) = &visible {
                layout::park(v, ws.as_deref())?;
            }
            t
        }
    };
    // With the script expanded (ctrl+b t), the console stays hidden; ctrl+b t brings back this one.
    if let Some(o) = &other {
        if state.get("parked").str() == Some(herdr::pane_id(o)) {
            state.set("parked", target.as_str().into());
        }
    }
    if visible.is_some() && focused == visible {
        herdr::focus(&target)?;
    }
    state.set("active", lang.into());
    saved.set(&key, state);
    env::write_json(&path, &saved);
    Ok((Some(target), started))
}

/// If the console was quit (q() or exit) and only its shell is left, start it again.
pub fn ensure_running(pane: &str, lang: &str) -> bool {
    if env::session_for(pane).is_some() {
        return false;
    }
    let Ok(info) = herdr::cli(&["pane", "process-info", "--pane", pane]) else { return false };
    let names: Vec<String> = info.get("process_info").get("foreground_processes").arr().iter()
        .map(|p| p.get("name").str().unwrap_or("").to_string()).collect();
    let shells = ["bash", "zsh", "fish", "sh", "dash"];
    // Only a shell waiting at an empty prompt: a command just typed there is still starting.
    let at_prompt = last_line(pane).ends_with(['$', '#', '%', '❯']);
    if !names.is_empty() && names.iter().all(|n| shells.contains(&n.as_str())) && at_prompt {
        // A console that was killed can leave stray input on the shell's line, unseen
        // (the terminal's answer to a question it had asked): Ctrl+U clears it first,
        // or the shell would read it with the command and refuse both.
        let _ = herdr::send_text(pane, "\x15");
        return herdr::start(pane, &command(lang)).is_ok();
    }
    false
}

/// The console for `lang`, in view and running, ready for input (started if needed).
pub fn ready(lang: &str) -> Result<String, String> {
    let (pane, started) = show(lang, true)?;
    let label = label(lang);
    let pane = pane.ok_or_else(|| trf!("No {label} pane. Use ctrl+b a", "No hay panel {label}. Usa ctrl+b a"))?;
    let mut started = started || ensure_running(&pane, lang);
    if started || env::session_for(&pane).is_none() {
        // Just started, or still starting: wait for its Corral session, then an empty prompt.
        // The first Python console can take a while (uv prepares its environment).
        let mut end = Instant::now() + Duration::from_secs(if started { 180 } else { 30 });
        let mut tried = Instant::now();
        while env::session_for(&pane).is_none() {
            // A console that just ended (R crashed or quit) gives the pane back to
            // its shell a moment later: start it again then.
            if !started && tried.elapsed() > Duration::from_millis(500) {
                tried = Instant::now();
                if ensure_running(&pane, lang) {
                    started = true;
                    end = Instant::now() + Duration::from_secs(180);
                }
            }
            if Instant::now() > end {
                return Err(trf!("the {label} console ({pane}) does not have Corral active; open one with ctrl+b a or mark it with ctrl+b m",
                                "la consola {label} ({pane}) no tiene Corral activo; ábrela con ctrl+b a o márcala con ctrl+b m"));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        wait_for_prompt(&pane, 60.0, lang, None)?;
    }
    Ok(pane)
}

#[cfg(test)]
mod tests {
    /// What a request waits for is read from what the others leave: one that runs, with its
    /// code in a line and since when; one whose popup nobody answered yet, never with the
    /// result it shows; else something of the user's.
    #[test]
    fn what_is_ahead_of_a_request() {
        use super::*;
        let base = crate::testdir::Gone(std::env::temp_dir().join(format!("corral-ahead-{}", std::process::id())));
        std::fs::create_dir_all(&base.0).unwrap();
        let write = |name: &str, text: &str| std::fs::write(base.0.join(name), text).unwrap();
        assert_eq!(ahead(&base.0), Ahead::Other);
        write("1-a.R", "x <- 1\n");
        write("1-a.out", "");
        write("1-a.json", "{}");
        assert_eq!(ahead(&base.0), Ahead::Other, "it ended");
        write("2-b.approve.json", r#"{"code":"unlink('a.csv')"}"#);
        assert_eq!(ahead(&base.0), Ahead::Asking("unlink('a.csv')".into()));
        write("2-b.approve.decision", "run");
        assert_eq!(ahead(&base.0), Ahead::Other, "answered");
        write("3-c.py", "print(patients)\n");
        write("3-c.review.json", r#"{"text":"patient 4711"}"#);
        assert_eq!(ahead(&base.0), Ahead::Asking("print(patients)".into()));
        std::thread::sleep(Duration::from_millis(20));
        write("3-c.py", "x = 1\npassword = (\n  'hunter2'\n)\n");
        assert_eq!(ahead(&base.0), Ahead::Asking("x = 1 password = ( …".into()));
        write("4-d.R", &format!("con <- open(password = 'hunter2'); {}\u{1b}[2J", "long ".repeat(40)));
        write("4-d.deadline", "0");
        write("4-d.out", "");
        let Ahead::Running(s, code) = ahead(&base.0) else { panic!("{:?}", ahead(&base.0)) };
        assert!(s < 60.0 && code.starts_with("con <- open(password = '…'); long") && code.chars().count() == CODE_SHOWN && code.ends_with('…'), "{s} {code}");
    }

    use super::*;

    /// Code without a language goes to the console in view, or to the only one open; with
    /// none, to the one a layout would start with: R isn't above Python.
    #[test]
    fn code_without_a_language_follows_the_console_in_view() {
        let pane = |lang: &str| crate::json::obj(vec![("pane_id", "w1:p1".into()), ("label", label(lang).into())]);
        let among = |open: &[&str], in_view: &str, start: &'static str| {
            lang_among(&open.iter().map(|l| pane(l)).collect::<Vec<_>>(), || in_view.to_string(), || start)
        };
        assert_eq!(among(&["r", "python"], "python", "r"), "python");
        assert_eq!(among(&["r", "python"], "r", "python"), "r");
        assert_eq!(among(&["python"], "r", "r"), "python");
        assert_eq!(among(&["r"], "python", "python"), "r");
        assert_eq!(among(&[], "r", "python"), "python");
        assert_eq!(among(&[], "r", "r"), "r");
    }

    #[test]
    fn sql_goes_in_a_raw_string_of_the_console_language() {
        assert_eq!(sql_call("r", "SELECT 1;\n"), r#"corral_sql(r"(SELECT 1;)")"#);
        assert_eq!(sql_call("r", r#"SELECT count(")") AS "a)""#), r#"corral_sql(r"-(SELECT count(")") AS "a)")-")"#);
        assert_eq!(sql_call("python", r#"SELECT "x""#), "corral_sql(r\"\"\"SELECT \"x\"\n\"\"\")");
        assert_eq!(sql_call("python", "SELECT 1"), "corral_sql(r\"\"\"SELECT 1\"\"\")");
        assert_eq!(sql_call("python", r#"SELECT '"""' AS q"#), r#"corral_sql("SELECT '\"\"\"' AS q")"#);
        // On a connection of the session, by its name; anything else isn't a name.
        assert_eq!(sql_call_on("SELECT 1", "db").as_deref(), Some(r#"corral_sql(r"(SELECT 1)", con = db)"#));
        assert_eq!(sql_call_on("SELECT 1", ".con_2").as_deref(), Some(r#"corral_sql(r"(SELECT 1)", con = .con_2)"#));
        assert_eq!(sql_call_on("SELECT 1", "NULLs").as_deref(), Some(r#"corral_sql(r"(SELECT 1)", con = NULLs)"#));
        for bad in ["", "1db", ".2x", "db)); unlink('x'", "db name", "_db", "NULL", "TRUE", "NA_real_", "if", "in", "...", "..1"] {
            assert_eq!(sql_call_on("SELECT 1", bad), None, "{bad:?}");
        }
    }
}
