//! `corral run`: an R or Python script, or code given to the command, in a process of its
//! own, apart from the consoles; `corral jobs`: the ones there are, what one prints, and a
//! way to stop one (crate::jobs_window has the palette's window and the pane).
//!
//! The session you share with an agent is one, and what takes minutes keeps it busy for
//! both. A script wants a process of its own anyway: objects left from before can change
//! what it gives. On a real log, agents ran more of them in their own shell (Rscript) than
//! requests over 30 seconds in the console, and there Corral kept the command but not the
//! files it wrote.
//!
//! It runs as Rscript or python would run it: from the folder the command ran in, with its
//! arguments, what is piped or redirected to it, the R profile R would read, its output as
//! it comes and its exit code. What runs is a copy of the script, made as it starts: R reads
//! a file as it runs it, and one edited meanwhile would go on with lines nobody judged. The
//! same rules as `corral eval` decide whether an agent's asks first (crate::gate reads the
//! script) and what comes back to it. Meanwhile r/verify.R and py/verify.py note what
//! corral eval notes about a request: checks, warnings, seeds, packages.
//!
//! Who starts it may not be there at the end: an agent's tool stops waiting, or is closed.
//! So the process isn't `corral run`'s but that of a second program with no parent here,
//! `corral _job`, which waits for its turn, starts it, sees it end and records it; `corral
//! run` only shows its output. Its line goes in the audit log as it starts and its end in
//! a second line (`ended`), which crate::audit::joined reads as one. When whoever asked
//! goes away, a job that started goes on, and one still waiting doesn't start.
//!
//! At most AT_ONCE run at the same time, in the order they were asked for. Each has a
//! folder in state_dir/jobs for a day: request.json (what was asked), job.json (how it
//! goes), run/ (the copy of the script), out.log and err.log, result.json (what R or
//! Python noted), end.json and kept/ (the objects --keep names, crate::kept).

use crate::env;
use crate::i18n::tr;
use crate::json::{obj, Value};
use std::fs::File;
use std::io::{IsTerminal, Read, Seek, SeekFrom, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// How many run at the same time: on a real log there were never more scripts at once, and
/// each R with its data can take gigabytes.
const AT_ONCE: usize = 3;
/// How long a job's folder stays once it ended; the audit log keeps the record.
const KEPT_SECONDS: u64 = 86400;
/// How long listing the project may take, before and after it.
const LIST_BUDGET: Duration = Duration::from_secs(2);
/// How long a job has to end after it is asked to, before it is made to.
const STOP_WAIT: Duration = Duration::from_secs(3);
const SIGINT: i32 = 2;
const SIGKILL: i32 = 9;
const SIGTERM: i32 = 15;
const LOCK_SH: i32 = 1;

pub(crate) fn dir() -> PathBuf {
    env::state_dir().join("jobs")
}

pub(crate) fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

fn usage() -> &'static str {
    tr("usage: corral run [--why TEXT] [--keep NAME…] SCRIPT [ARGS…]   (an .R or .py file, as Rscript or python runs it)\n\
        \x20      corral run [--why TEXT] [--keep NAME…] [--lang r|python] -e CODE [-e CODE…] [ARGS…]   (or the code on stdin)\n\
        In a process of its own, apart from your console; corral jobs lists them and stops one.\n\
        --keep fit,sales saves those objects as it ends; corral_kept(\"fit\") brings one to the console.",
       "uso: corral run [--why TEXTO] [--keep NOMBRE…] SCRIPT [ARGUMENTOS…]   (un archivo .R o .py, como lo corre Rscript o python)\n\
        \x20    corral run [--why TEXTO] [--keep NOMBRE…] [--lang r|python] -e CÓDIGO [-e CÓDIGO…] [ARGUMENTOS…]   (o el código por stdin)\n\
        En un proceso propio, aparte de tu consola; corral jobs los muestra y detiene uno.\n\
        --keep modelo,ventas guarda esos objetos al terminar; corral_kept(\"modelo\") trae uno a la consola.")
}

fn jobs_usage() -> &'static str {
    tr("usage: corral jobs [--json]   (what corral run has running, waiting, and ended in the last day)\n\
        \x20      corral jobs show [ID] [--split]   (what one prints, as it comes, the last one by default; --split, in a pane of its own)\n\
        \x20      corral jobs stop [ID]   (an agent, only what it started)",
       "uso: corral jobs [--json]   (lo que corral run tiene en curso, en espera y terminado en el último día)\n\
        \x20    corral jobs show [ID] [--split]   (lo que imprime uno, a medida que llega; sin ID, el último; --split, en un panel propio)\n\
        \x20    corral jobs stop [ID]   (un agente, solo lo que inició)")
}

/// What `corral run` was asked for.
#[derive(Debug, PartialEq)]
struct Asked {
    lang: &'static str,
    /// The script, as it was named. None for code given to the command.
    script: Option<String>,
    /// That code; empty for a script.
    code: String,
    /// What follows the script, or the code: its own arguments.
    args: Vec<String>,
    purpose: Option<String>,
    /// The environment variables set for it that its code reads, as a shell sets them
    /// (`REGISTER=1`): what they decide isn't in the code (set_for).
    variables: Vec<String>,
    /// The objects to save for the console as it ends (crate::kept).
    keep: Vec<String>,
    /// The mark of its deletes (crate::deletes), when an earlier yes to them is why it runs.
    mark: Option<String>,
}

impl Asked {
    /// The command for the log, the popup and `corral jobs`, with what it was told by
    /// environment variables: a rehearsal and the real run can differ only in one.
    fn command(&self) -> String {
        let words = self.script.iter().chain(&self.args).map(|w| env::sh_quote(w));
        self.variables.iter().cloned().chain(["corral run".to_string()]).chain(self.keeps()).chain(words).collect::<Vec<_>>().join(" ")
    }

    fn keeps(&self) -> Option<String> {
        (!self.keep.is_empty()).then(|| format!("--keep {}", self.keep.join(",")))
    }
}

/// How long a variable's value is shown, in characters.
const VALUE_MOST: usize = 100;

/// Whether a variable may hold a secret, and is named without its value. Wider than what
/// asks (crate::risk::is_secret_name): these values were in no log before, and one hidden
/// for nothing costs little. By its name, in Spanish too, or one that ends in PW (DB_PW,
/// PGPW); an address with a user in it; or a long run of letters and digits, as tokens are.
fn may_be_secret(name: &str, value: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    let user_in_it = value.split_once("://").is_some_and(|(_, rest)| rest.split('/').next().is_some_and(|host| host.contains('@')));
    let token = |run: &str| run.len() >= 20 && run.contains(|c: char| c.is_ascii_digit()) && run.contains(|c: char| c.is_ascii_alphabetic());
    crate::risk::is_secret_name(name) || ["PASS", "KEY", "AUTH", "CRED", "DSN", "CONN", "CLAVE", "CONTRASE"].iter().any(|w| upper.contains(w))
        || upper.split(|c: char| !c.is_ascii_alphabetic()).any(|w| w.ends_with("PW") || w == "PSW")
        || user_in_it || value.split(|c: char| !c.is_ascii_alphanumeric()).any(token)
}

/// Of the variables a script `names`, those `set` for it, as a shell sets them: not what
/// every process has (your home folder, the language), nor a secret's value.
fn set_for(names: Vec<String>, set: impl Fn(&str) -> Option<String>) -> Vec<String> {
    const EVERY_PROCESS: &[&str] = &["HOME", "USER", "LOGNAME", "PATH", "SHELL", "PWD", "OLDPWD", "LANG", "LANGUAGE", "TERM", "TMPDIR", "TMP", "TEMP",
                                     "HOSTNAME", "DISPLAY"];
    const THEIRS: &[&str] = &["LC_", "XDG_", "HERDR_", "CORRAL_"];
    names.into_iter().filter(|n| !EVERY_PROCESS.contains(&n.as_str()) && !THEIRS.iter().any(|p| n.starts_with(p)))
        .filter_map(|n| set(&n).filter(|v| !v.is_empty()).map(|v| (n, v)))
        .map(|(n, v)| {
            if may_be_secret(&n, &v) {
                return format!("{n}=…");
            }
            let v = v.replace(['\n', '\r'], " ");
            let short: String = v.chars().take(VALUE_MOST).collect();
            format!("{n}={}", env::sh_quote(&if short.len() < v.len() { format!("{short}…") } else { short }))
        })
        .collect()
}

/// The mark of a job whose script deletes files (crate::deletes): the scripts it loads and all
/// it is told besides: where it runs, its arguments, the variables it could read (of those
/// `set`) and the files with settings. A secret's value counts: only the session's own private
/// list keeps the mark.
fn mark_of_deletes(lang: &str, args: &[String], script: &Path, written: &str, cwd: &Path, set: &[(String, String)]) -> Option<String> {
    let python = lang == "python";
    let name = crate::gate::shown_name(&script.display().to_string(), Some(cwd));
    let scripts = crate::deletes::with_loaded(python, vec![(name, written.to_string())], script, cwd)?;
    let mut told = vec![lang.to_string(), cwd.display().to_string()];
    told.extend(args.iter().map(|a| format!("argument {a}")));
    told.extend(crate::deletes::variables_told(&scripts, set));
    told.extend(crate::deletes::files_told(python, &scripts, args, script, cwd)?);
    if !python {
        let named = std::env::var_os("R_ENVIRON_USER").map(PathBuf::from);
        let environ = [cwd.join(".Renviron"), env::home().join(".Renviron")].into_iter().chain(named).collect();
        told.extend(crate::deletes::start_told(environ, r_profile(cwd), cwd)?);
    }
    Some(crate::deletes::mark(&scripts, &told))
}

/// The environment of this process, which a job's program gets too.
fn environment() -> Vec<(String, String)> {
    std::env::vars_os().map(|(n, v)| (n.to_string_lossy().into_owned(), v.to_string_lossy().into_owned())).collect()
}

/// None when it asked for help. What comes after the script is the script's, `--help` too.
/// `here`: the language of code given without one (console::lang_here).
fn parse(args: &[String], stdin: impl FnOnce() -> Option<String>, here: impl Fn() -> &'static str) -> Result<Option<Asked>, String> {
    let (mut lang, mut purpose, mut keep, mut code, mut rest) = (None, None, Vec::new(), Vec::new(), Vec::new());
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = || it.next().cloned().ok_or_else(|| trf!("{a} needs a value\n{}", "falta el valor de {a}\n{}", usage()));
        match a.as_str() {
            "-h" | "--help" => return Ok(None),
            "--lang" => lang = Some(match value()?.as_str() { "r" | "R" => "r", "python" => "python", _ => return Err(usage().into()) }),
            "--why" => purpose = crate::eval::purpose_line(&value()?),
            "--keep" => keep.push(value()?),
            "-e" | "-c" | "--expr" => code.push(value()?),
            "--" => {
                rest.extend(it.by_ref().cloned());
            }
            "-" if code.is_empty() => {
                code.push(stdin().unwrap_or_default());
                rest.extend(it.by_ref().cloned());
                return inline(lang.unwrap_or_else(here), code, rest, purpose, &keep).map(Some);
            }
            o if o.starts_with('-') && rest.is_empty() => return Err(trf!("unknown option {o}\n{}", "opción desconocida {o}\n{}", usage())),
            _ => {
                rest.push(a.clone());
                rest.extend(it.by_ref().cloned());
            }
        }
    }
    if code.is_empty() && rest.is_empty() {
        code.extend(stdin());
    }
    if !code.is_empty() {
        return inline(lang.unwrap_or_else(here), code, rest, purpose, &keep).map(Some);
    }
    if rest.is_empty() {
        return Err(usage().into());
    }
    let script = rest.remove(0);
    let lang = crate::verify::lang_of(Path::new(&script)).or(lang)
        .ok_or_else(|| trf!("{script} isn't an R or Python script (.R, .py): say which with --lang, or render a document with corral render",
                            "{script} no es un script de R o Python (.R, .py): di cuál con --lang, o renderiza un documento con corral render"))?;
    let keep = crate::kept::names(&keep, lang)?;
    Ok(Some(Asked { lang, script: Some(script), code: String::new(), args: rest, purpose, variables: Vec::new(), keep, mark: None }))
}

fn inline(lang: &'static str, code: Vec<String>, args: Vec<String>, purpose: Option<String>, keep: &[String]) -> Result<Asked, String> {
    let code = code.join("\n");
    if code.trim().is_empty() {
        return Err(tr("no code to run", "no hay código que ejecutar").into());
    }
    Ok(Asked { lang, script: None, code, args, purpose, variables: Vec::new(), keep: crate::kept::names(keep, lang)?, mark: None })
}

/// The consoles a job has to do with: this workspace's, and the project's in any other.
/// Their rules are its rules too, and their variables name folders of the project's.
fn consoles(ws: Option<&str>, root: &Path) -> Vec<Value> {
    let here = |s: &Value| env::in_herdr() && ws.is_some() && s.get("workspace_id").str() == ws;
    env::sessions().into_iter().filter(|s| here(s) || [s.get("started_in"), s.get("cwd")].into_iter().filter_map(|d| d.str())
        .any(|d| near(Path::new(d), root))).collect()
}

/// Whether two folders are of the same project: one holds the other, or they are one.
pub(crate) fn near(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

/// The script named `name` from `cwd`, without its `.` and `..` when that leaves the same
/// file: after a link to a folder, `..` is the folder above where the link leads.
fn script_path(cwd: &Path, name: &str) -> PathBuf {
    let (given, plain) = (cwd.join(name), crate::risk::lexical(&cwd.join(name)));
    match std::fs::canonicalize(&given) {
        Ok(real) if std::fs::canonicalize(&plain).ok().as_ref() != Some(&real) => real,
        _ => plain,
    }
}

/// The rules for what runs in `cwd`: its folder's, its script's and its consoles', the
/// stricter. One marked sensitive covers what runs next to it.
fn rules(script: Option<&Path>, cwd: &Path, root: &Path, sessions: impl Iterator<Item = (PathBuf, Value)>) -> crate::profile::Rules {
    sessions.map(|(dir, meta)| crate::profile::session_rules(&dir, &meta))
        .chain([crate::profile::script_rules(cwd, root)])
        .fold(crate::profile::script_rules(script.unwrap_or(cwd), root), crate::profile::stricter)
}

/// Whether an agent asks. Yours come from a terminal, in a pane herdr sees no agent in:
/// with no terminal at all, the rules hold, whoever it is.
pub(crate) fn by_agent() -> bool {
    let typed = std::io::stdin().is_terminal() || std::io::stdout().is_terminal() || std::io::stderr().is_terminal();
    let yours = std::env::var_os("HERDR_PLUGIN_ID").is_some() || typed;
    !yours || crate::theme::agent_caller()
}

/// A refusal, or anything else that keeps it from running: what the agent hears, exit 3.
fn stopped_here(lines: &[&str]) -> ! {
    for l in lines {
        eprintln!("[corral] {l}");
    }
    std::process::exit(3)
}

pub fn run(args: &[String]) -> Result<(), String> {
    let stdin = || {
        let mut text = String::new();
        (!std::io::stdin().is_terminal()).then(|| std::io::stdin().read_to_string(&mut text)).and_then(Result::ok).map(|_| text)
    };
    let here = || {
        let ws = env::current_workspace();
        crate::console::lang_here(ws.as_deref(), &crate::herdr::panes(ws.as_deref()))
    };
    let Some(mut asked) = parse(args, stdin, here)? else {
        println!("{}", usage());
        return Ok(());
    };
    let cwd = std::env::current_dir().and_then(std::fs::canonicalize).map_err(|e| e.to_string())?;
    let script = asked.script.as_ref().map(|s| script_path(&cwd, s));
    if let Some(s) = script.as_ref().filter(|s| !s.is_file()) {
        return Err(trf!("{} doesn't exist", "{} no existe", s.display()));
    }
    let agent = by_agent();
    let root = crate::verify::folder_root(&cwd);
    let ws = env::current_workspace();
    let sessions = consoles(ws.as_deref(), &root);
    let id = {
        let (_, _, _, h, m, s) = env::local_now();
        format!("{h:02}{m:02}{s:02}-{}", env::random_hex(3))
    };
    let jdir = dir().join(&id);
    let (entry, output, sensitive) = if agent {
        let (entry, output) = judge(&mut asked, script.as_deref(), &id, &cwd, &root, ws.as_deref(), &sessions);
        let sensitive = entry.get("sensitive") == &Value::Bool(true);
        (entry, output, sensitive)
    } else {
        // Yours runs as you typed it, and the audit log is of what agents run. What it
        // keeps goes to a console an agent can use, so where it ran counts then.
        let sensitive = !asked.keep.is_empty() && rules(script.as_deref(), &cwd, &root, sessions.iter().map(|s| (folder_of(s), s.clone()))).sensitive;
        (Value::Null, "full", sensitive)
    };
    let sha = entry.get("scripts").arr().first().map(|s| s.get("sha256").clone()).unwrap_or(Value::Null);

    remove_old();
    env::make_private(&dir());
    env::make_private(&jdir);
    let text = |p: &Path| Value::from(p.display().to_string());
    let code_file = jdir.join(if asked.lang == "r" { "code.R" } else { "code.py" });
    if script.is_none() {
        let body = if asked.code.ends_with('\n') { asked.code.clone() } else { format!("{}\n", asked.code) };
        env::write_private(&code_file, body.as_bytes()).map_err(|e| e.to_string())?;
    }
    // Both going to the same place (`2>&1`, a terminal), they keep the order they came in.
    let places: Vec<std::fs::Metadata> = [1, 2].into_iter().filter_map(open_file).collect();
    let together = places.len() == 2 && file_id(&places[0]) == file_id(&places[1]);
    // The files its output goes to (`> run.log`) are the shell's, not what the script wrote.
    let logs: Vec<Value> = places.iter().filter(|m| m.is_file()).map(|m| file_id(m).into()).collect();
    let request = obj(vec![
        ("id", id.as_str().into()),
        ("lang", asked.lang.into()),
        ("command", if script.is_some() { asked.command() } else { asked.code.clone() }.into()),
        ("run", asked.script.clone().unwrap_or_else(|| code_file.display().to_string()).into()),
        ("inline", script.is_none().into()),
        ("args", Value::Arr(asked.args.iter().map(|a| a.as_str().into()).collect())),
        ("cwd", text(&cwd)),
        ("root", text(&root)),
        ("sessions", Value::Arr(sessions.iter().filter_map(|s| s.get("dir").str().map(Value::from)).collect())),
        ("sha256", sha),
        ("mark", asked.mark.as_deref().map(Value::from).unwrap_or(Value::Null)),
        ("output", output.into()),
        ("sensitive", sensitive.into()),
        ("keep", Value::Arr(asked.keep.iter().map(|n| n.as_str().into()).collect())),
        ("together", together.into()),
        ("logs", Value::Arr(logs)),
        ("agent", agent.into()),
        ("agent_pane", std::env::var("HERDR_PANE_ID").ok().map(Value::from).unwrap_or(Value::Null)),
        ("purpose", asked.purpose.as_deref().map(Value::from).unwrap_or(Value::Null)),
        ("asked", now().into()),
        ("entry", entry.clone()),
    ]);
    env::write_private(&jdir.join("request.json"), request.to_json().as_bytes()).map_err(|e| e.to_string())?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut watch = Command::new(exe);
    watch.args(["_job", &id]);
    // What the script reads, as it is here: a file, a pipe. Not a terminal, which a process
    // apart can't read, nor what the code itself came from.
    let input = (script.is_some() && !std::io::stdin().is_terminal()).then(input_to_pass).flatten();
    if let Some(fd) = &input {
        watch.arg(fd.as_raw_fd().to_string());
    }
    let watcher = env::spawn_apart(&mut watch).map_err(|e| e.to_string())?;
    drop(input);
    std::process::exit(follow(&jdir, &request, watcher))
}

/// The folder of a console's session.
fn folder_of(session: &Value) -> PathBuf {
    session.get("dir").str().map(PathBuf::from).unwrap_or_default()
}

/// What the rules say of an agent's job, as `corral eval` and the gate before its own shell
/// (crate::gate) say it: its line for the audit log, once it may run, and what comes back.
/// When it may not, the log has it and this process ends here, with 3. `asked` leaves with
/// the variables it was given.
fn judge(asked: &mut Asked, script: Option<&Path>, id: &str, cwd: &Path, root: &Path, ws: Option<&str>, sessions: &[Value]) -> (Value, &'static str) {
    let rules = rules(script, cwd, root, sessions.iter().map(|s| (folder_of(s), s.clone())));
    // This workspace's console of its language: what you allowed there doesn't ask again.
    let lang_is = |s: &Value, l: &str| s.get("lang").str().unwrap_or("r") == l;
    let here: Vec<&Value> = sessions.iter().filter(|s| ws.is_some() && s.get("workspace_id").str() == ws).collect();
    let console = here.iter().find(|s| lang_is(s, asked.lang)).copied();
    let since = console.and_then(|s| s.get("started").num());
    // What is allowed is named from the folder it runs in, which can be another than the
    // console's: a copy of the project, where the same name is another script.
    let mut runs = crate::profile::Runs::at(cwd);

    // The script as it is now, kept by its SHA-256: the command alone doesn't say what ran.
    // Before it is read to be judged: one that changes after this doesn't run.
    let kept = script.map(|s| crate::outside::kept_script(s, Some(root)).0);
    let named = asked.script.clone();
    let plan = crate::outside::Planned {
        program: "corral run".into(), lang: asked.lang, dir: Some(cwd.to_path_buf()),
        file: script.map(|s| s.display().to_string()), code: script.is_none().then(|| asked.code.clone()), told: false,
    };
    // Code no file of the project keeps, as corral eval notes it.
    let written = script.map(|s| std::fs::read_to_string(s).unwrap_or_default()).unwrap_or_else(|| asked.code.clone());
    let mut code_outside = crate::risk::scripts_outside(&written, asked.lang, cwd);
    if let Some(s) = script.filter(|s| crate::risk::is_outside(s, root)) {
        code_outside.insert(0, s.display().to_string());
    }
    let judged = if rules.access == "off" { crate::gate::Judged::default() } else {
        let (mut judged, names) = crate::risk::with_variables_named(&written, asked.lang, || crate::gate::judge(&plan, Some(cwd), since));
        // Deletes that ask again only when the run is another. Code given to the command isn't
        // a script's: it asks each time.
        if let (Some(s), Some(r)) = (script, judged.asks.iter_mut().find(|r| r.kind == "deletes")) {
            r.mark = mark_of_deletes(asked.lang, &asked.args, s, &written, cwd, &environment());
        }
        asked.variables = set_for(names, |n| std::env::var(n).ok());
        runs = runs.clone().told(!asked.variables.is_empty());
        judged
    };
    let texts = |v: &[crate::risk::Reason]| v.iter().map(|r| r.text.clone()).collect::<Vec<_>>();
    let list = |v: &[String]| Value::Arr(v.iter().map(|t| t.as_str().into()).collect());

    let mut entry = obj(vec![
        ("decision", "ran".into()),
        ("lang", asked.lang.into()),
        ("job", true.into()),
        ("request", id.into()),
        ("agent_pane", std::env::var("HERDR_PANE_ID").ok().map(Value::from).unwrap_or(Value::Null)),
        ("workspace", ws.map(Value::from).unwrap_or(Value::Null)),
        ("access", rules.access.into()),
        ("output", rules.output.into()),
        ("code", if named.is_some() { asked.command() } else { asked.code.clone() }.into()),
        ("project", crate::audit::project_of(root).into()),
    ]);
    if let Some(s) = console.or(here.first().copied()) {
        entry.set("session", s.get("id").clone());
        entry.set("session_started", s.get("started").clone());
    }
    if let Some(p) = &asked.purpose {
        entry.set("purpose", p.as_str().into());
    }
    if !code_outside.is_empty() {
        entry.set("code_outside", list(&code_outside));
    }
    if rules.sensitive {
        entry.set("sensitive", true.into());
    }
    // A script's are in its command, as its arguments are.
    if named.is_none() && !asked.variables.is_empty() {
        entry.set("variables", list(&asked.variables));
    }
    if named.is_none() && !asked.keep.is_empty() {
        entry.set("keep", list(&asked.keep));
    }
    match kept {
        Some(k) => entry.set("scripts", Value::Arr(vec![k])),
        // A script's arguments are in its command.
        None if !asked.args.is_empty() => entry.set("args", list(&asked.args)),
        None => {}
    }
    let record = |entry: &Value, decision: &str, note: Option<&str>| {
        let mut e = entry.clone();
        e.set("decision", decision.into());
        if let Some(n) = note {
            e.set("note", n.into());
        }
        crate::audit::record(e);
    };
    if rules.access == "off" {
        record(&entry, "blocked", None);
        stopped_here(&[tr("agents can't run code here (corral config agents off). Nothing ran; ask the user.",
                          "los agentes no pueden ejecutar código aquí (corral config agents off). No se ejecutó nada; pregúntale al usuario.")]);
    }
    let all = || judged.asks.iter().chain(&judged.quiet);
    let models: Vec<String> = all().filter(|r| r.kind == "models").flat_map(|r| r.what.iter().cloned()).collect();
    if !models.is_empty() {
        entry.set("models", list(&models));
    }
    let noted: Vec<String> = if rules.access == "on" { all().map(|r| r.text.clone()).collect() } else { texts(&judged.quiet) };
    if !noted.is_empty() && rules.access != "ask" {
        entry.set("noted", list(&noted));
    }
    let (mut asking, mut applied): (Vec<crate::risk::Reason>, Vec<String>) = (Vec::new(), Vec::new());
    let mut why = Vec::new();
    if rules.access == "balanced" {
        let allows = console.filter(|_| !judged.asks.is_empty()).map(|s| crate::profile::session_allows_at(&folder_of(s), &runs)).unwrap_or_default();
        for r in &judged.asks {
            let (left, used) = crate::risk::still_asks(r, &allows, &[]);
            if r.kind == "deletes" && !used.is_empty() {
                asked.mark = r.mark.clone();
            }
            asking.extend(left);
            applied.extend(used.into_iter().filter(|u| !applied.contains(u)).collect::<Vec<_>>());
        }
        why = texts(&asking);
        // A script Corral couldn't read is for you to look at.
        if script.is_some() && judged.shown.is_none() {
            why.push(tr("runs a script Corral can't read (larger than 1 MB, or not text)", "corre un script que Corral no puede leer (de más de 1 MB, o que no es texto)").into());
        }
        entry.set("risk", list(&judged.asks.iter().map(|r| r.text.clone()).chain(why.iter().skip(asking.len()).cloned()).collect::<Vec<_>>()));
        if !applied.is_empty() {
            entry.set("allowed", list(&applied));
        }
    }
    if rules.access != "ask" && why.is_empty() {
        return (entry, rules.output);
    }

    entry.set("asked", true.into());
    if !why.is_empty() {
        entry.set("why", list(&why));
    }
    let offer = match console.filter(|_| why.len() == asking.len()) {
        Some(s) => crate::profile::Offer::of(&folder_of(s), asking.iter().map(|r| (r, &runs))),
        None => crate::profile::Offer::nothing(),
    };
    let body = match (&named, &judged.shown) {
        (Some(n), Some((_, code))) => format!("{}\n\n── {n} ──\n{code}", asked.command()),
        (Some(_), None) => asked.command(),
        (None, _) => {
            let set = (!asked.variables.is_empty()).then(|| format!("# {} {}\n", tr("set for it:", "definidas para esto:"), asked.variables.join(" ")));
            let keeps = asked.keeps().map(|k| format!("# {k}\n"));
            format!("{}{}{}", set.unwrap_or_default(), keeps.unwrap_or_default(), asked.code)
        }
    };
    let name = named.as_deref().and_then(|n| Path::new(n).file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    match crate::eval::approve_job(&name, &body, asked.lang, rules.output, &why, &offer, asked.purpose.as_deref()) {
        Ok(crate::eval::Approval::Run) => {}
        Ok(crate::eval::Approval::RunForSession) => {
            match offer.allow(since) {
                Ok(lasts) => {
                    entry.set("granted", list(&offer.named()));
                    if lasts {
                        entry.set("granted_for", "project".into());
                    }
                }
                Err(_) => env::notify(tr("Not allowed for the session", "No se autorizó para la sesión"),
                                 tr("This runs, but I couldn't save the permission: the next one asks again.",
                                    "Esto corre, pero no pude guardar la autorización: el próximo vuelve a preguntar.")),
            }
        }
        Ok(crate::eval::Approval::Refused(note)) => {
            record(&entry, "refused", note.as_deref());
            match &note {
                Some(n) => stopped_here(&[tr("the user refused this: nothing ran. They said why; take it into account and don't run it again:",
                                             "el usuario lo rechazó: no se ejecutó nada. Dijo por qué; tenlo en cuenta y no lo vuelvas a correr:"),
                                          &format!("\"{n}\"")]),
                None => stopped_here(&[tr("the user refused this: nothing ran. Don't run it again unless they ask for it.",
                                          "el usuario lo rechazó: no se ejecutó nada. No lo repitas salvo que te lo pida.")]),
            }
        }
        Err(e) => {
            record(&entry, "not approved", None);
            stopped_here(&[&e]);
        }
    }
    (entry, rules.output)
}

/// This process's input in a descriptor that the program it starts gets too, with the same
/// number.
fn input_to_pass() -> Option<OwnedFd> {
    extern "C" {
        fn dup(fd: i32) -> i32;
    }
    // SAFETY: dup() of a descriptor, which gives a new one that is only ours.
    let fd = unsafe { dup(0) };
    (fd > 2).then(|| unsafe { OwnedFd::from_raw_fd(fd) })
}

/// What a descriptor of this process goes to: a file, a pipe, a terminal.
fn open_file(fd: i32) -> Option<std::fs::Metadata> {
    // SAFETY: the descriptor is only looked at, while this process has it open.
    let fd = unsafe { std::os::fd::BorrowedFd::borrow_raw(fd) };
    File::from(fd.try_clone_to_owned().ok()?).metadata().ok()
}

/// Which file it is, whatever its name.
fn file_id(m: &std::fs::Metadata) -> String {
    use std::os::unix::fs::MetadataExt;
    format!("{}:{}", m.dev(), m.ino())
}

/// Set when Ctrl+C reaches `corral run`: it asks for the job to stop, and waits for it.
static INTERRUPTED: AtomicBool = AtomicBool::new(false);

extern "C" fn interrupted(_: i32) {
    INTERRUPTED.store(true, Ordering::SeqCst);
}

/// Between two looks at a job that started at `start`: a short one is answered at once, and
/// a long one costs next to nothing.
fn pause(start: Instant) {
    let ms = match start.elapsed().as_secs() {
        0..=4 => 10,
        5..=59 => 50,
        _ => 200,
    };
    std::thread::sleep(Duration::from_millis(ms));
}

/// A log that grows, copied from where the last copy ended.
pub(crate) struct Tail {
    pub(crate) file: PathBuf,
    pub(crate) at: u64,
}

impl Tail {
    pub(crate) fn copy(&mut self, to: &mut dyn Write) {
        let Ok(mut f) = File::open(&self.file) else { return };
        if f.seek(SeekFrom::Start(self.at)).is_err() {
            return;
        }
        let mut buf = [0u8; 1 << 16];
        while let Ok(n @ 1..) = f.read(&mut buf) {
            // Nobody reads it any more (`| head`): the job goes on, as Rscript would.
            let _ = to.write_all(&buf[..n]);
            self.at += n as u64;
        }
        let _ = to.flush();
    }
}

/// `corral run` once its job is in other hands: show its output as it comes, then what
/// Corral noted, and give back its exit code.
fn follow(jdir: &Path, request: &Value, mut watcher: std::process::ChildStdin) -> i32 {
    extern "C" {
        fn signal(sig: i32, handler: usize) -> usize;
    }
    // SAFETY: the handler only stores to an atomic, which is async-signal-safe.
    unsafe { signal(SIGINT, interrupted as extern "C" fn(i32) as usize) };
    let mode = request.get("output").str().unwrap_or("structure");
    let lang = request.get("lang").str().unwrap_or("r");
    let (mut out, mut err) = (Tail { file: jdir.join("out.log"), at: 0 }, Tail { file: jdir.join("err.log"), at: 0 });
    let start = Instant::now();
    let (mut told, mut stopping) = (false, false);
    let job = loop {
        // Looked at before its output is copied: what it wrote last is there then.
        let there = watched(jdir);
        let job = env::read_json(&jdir.join("job.json"));
        if mode == "full" {
            out.copy(&mut std::io::stdout().lock());
            err.copy(&mut std::io::stderr().lock());
        }
        if job.get("state").str() == Some("ended") {
            break job;
        }
        if !there && start.elapsed() > Duration::from_secs(5) {
            eprintln!("[corral] {}", tr("whoever watched this job ended before it did, so how it ended isn't known (corral jobs)",
                                        "quien vigilaba este trabajo terminó antes que él, así que no se sabe cómo terminó (corral jobs)"));
            return 1;
        }
        if !told && job.get("state").str() == Some("waiting") && start.elapsed() > Duration::from_secs(1) {
            told = true;
            eprintln!("[corral] {}", trf!("{AT_ONCE} jobs are running, the most at the same time: this one starts when its turn comes (corral jobs)",
                                          "hay {AT_ONCE} trabajos corriendo, el máximo a la vez: este parte cuando le toque (corral jobs)"));
        }
        if INTERRUPTED.load(Ordering::SeqCst) && !stopping {
            stopping = true;
            let _ = watcher.write_all(&[STOP]);
        }
        pause(start);
    };
    let end = env::read_json(&jdir.join("end.json"));
    if job.get("status").str() == Some("not run") {
        eprintln!("[corral] {}", job.get("why").str().unwrap_or(""));
        return if stopping { 130 } else { 2 };
    }
    let mut kept = mode == "structure";
    if mode == "review" {
        let text = Printed::read(&[&out.file, &err.file]).text();
        let dir = env::state_dir().join("requests");
        let _ = std::fs::create_dir_all(&dir);
        let full = crate::eval::clip_output(text.trim_end(), REVIEW_CHARS, None);
        // Nothing to see needs no question.
        let share = text.trim().is_empty() || crate::eval::review(&dir, request.get("id").str().unwrap_or("job"), &full, lang, 0);
        let _ = watcher.write_all(&[if share { SHARE } else { KEEP }]);
        kept = !share;
        if share {
            println!("{full}");
        }
    }
    if kept {
        println!("{}", structure(&job, &end, &out.file, &err.file));
        if mode == "review" {
            println!("{}", tr("[corral] the user kept this result to themselves; you got only its structure. Ask them what they found, or for what you need.",
                              "[corral] el usuario se guardó este resultado; recibiste solo su estructura. Pregúntale qué encontró, o pídele lo que necesitas."));
        }
    }
    // Its end is in the log once nobody watches it.
    let wait = Instant::now();
    while watched(jdir) && wait.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(5));
    }
    let noted: Vec<String> = request.get("entry").get("noted").arr().iter().filter_map(|n| n.str().map(String::from)).collect();
    for line in crate::eval::agent_notes(&noted, None, &end, kept).into_iter().chain(crate::kept::lines(&job, mode != "full")) {
        eprintln!("{line}");
    }
    if job.get("status").str() == Some("stopped") {
        eprintln!("[corral] {}", tr("stopped before its end; the files it had written stay as they are", "detenido antes de terminar; los archivos que ya había escrito quedan como están"));
        return 130;
    }
    let exit = job.get("exit").num().map_or(1, |n| n as i32);
    if exit == 128 + SIGKILL {
        eprintln!("[corral] {}", tr("something killed it (signal 9): usually the system, out of memory", "algo lo mató (señal 9): suele ser el sistema, por falta de memoria"));
    }
    exit
}

/// The most of a job's output that its review shows, in characters.
const REVIEW_CHARS: usize = 20_000;
/// As many bytes as those characters can take.
const REVIEW_BYTES: usize = REVIEW_CHARS * 4;

/// What a job printed, read through without holding it: a log can be larger than the
/// memory there is. Its start and its end, each up to REVIEW_BYTES, and how many lines.
#[derive(Default)]
struct Printed {
    start: Vec<u8>,
    end: std::collections::VecDeque<u8>,
    lines: usize,
}

impl Printed {
    fn read(files: &[&Path]) -> Printed {
        let mut p = Printed::default();
        let mut buf = vec![0u8; 1 << 16];
        for mut f in files.iter().filter_map(|f| File::open(f).ok()) {
            while let Ok(n @ 1..) = f.read(&mut buf) {
                p.lines += buf[..n].iter().filter(|c| **c == b'\n').count();
                let fits = n.min(REVIEW_BYTES - p.start.len());
                p.start.extend(&buf[..fits]);
                p.end.extend(&buf[fits..n]);
                p.end.drain(..p.end.len().saturating_sub(REVIEW_BYTES));
            }
        }
        p
    }

    /// Whole when it is short. A longer one is always more than REVIEW_CHARS, with the
    /// first and the last of them as they were.
    fn text(mut self) -> String {
        self.start.extend(&self.end);
        String::from_utf8_lossy(&self.start).into_owned()
    }
}

/// What comes back when the rules keep its output from the agent: whether it worked, how
/// much it printed, and the shape of the objects it left.
fn structure(job: &Value, end: &Value, out: &Path, err: &Path) -> String {
    let printed = Printed::read(&[out, err]).lines;
    let mut lines = vec![trf!("[corral] restricted output: the agent doesn't see values ({printed} lines printed)",
                              "[corral] salida restringida: el agente no ve valores ({printed} líneas impresas)")];
    match job.get("status").str() {
        Some("ok") => lines.push(tr("[corral] it ran to its end", "[corral] corrió hasta el final").into()),
        Some("error") => lines.push(trf!("[corral] it ended in an error (exit code {})", "[corral] terminó con un error (código de salida {})",
                                         job.get("exit").num().map(|n| n.to_string()).unwrap_or_else(|| "?".into()))),
        _ => {}
    }
    let warnings = end.get("warnings").arr().len();
    if warnings > 0 {
        lines.push(trf!("[corral] {warnings} warning(s), not shown", "[corral] {warnings} advertencia(s), sin mostrar"));
    }
    let shapes: Vec<String> = job.get("objects").arr().iter().take(40).map(|o| {
        let (name, class) = (o.get("name").str().unwrap_or("?"), o.get("class").str().unwrap_or(""));
        match (o.get("rows").num(), o.get("cols").num()) {
            (Some(r), Some(c)) => format!("{name} ({class}, {r} × {c})"),
            _ => format!("{name} ({class})"),
        }
    }).collect();
    if !shapes.is_empty() {
        lines.push(trf!("[corral] objects it left: {}", "[corral] objetos que dejó: {}", shapes.join("; ")));
    }
    lines.join("\n")
}

// ---- the one that watches a job

/// What `corral run` tells it: stop the job; the user shared its result, or kept it.
const STOP: u8 = b's';
const SHARE: u8 = b'y';
const KEEP: u8 = b'n';

/// What it knows of whoever asked for the job, from the pipe between them.
#[derive(Clone)]
struct Caller(Arc<[AtomicU8; 3]>);

impl Caller {
    fn listen() -> Caller {
        let caller = Caller(Arc::new([AtomicU8::new(0), AtomicU8::new(0), AtomicU8::new(0)]));
        let heard = caller.clone();
        std::thread::spawn(move || {
            let mut word = [0u8; 1];
            while std::io::stdin().read_exact(&mut word).is_ok() {
                let at = if word[0] == STOP { 1 } else { 2 };
                heard.0[at].store(word[0], Ordering::SeqCst);
            }
            heard.0[0].store(1, Ordering::SeqCst);
        });
        caller
    }

    fn gone(&self) -> bool {
        self.0[0].load(Ordering::SeqCst) != 0
    }

    fn stops(&self) -> bool {
        self.0[1].load(Ordering::SeqCst) != 0
    }

    /// Whether the user shared the result: None until they say.
    fn shared(&self) -> Option<bool> {
        match self.0[2].load(Ordering::SeqCst) {
            0 => None,
            w => Some(w == SHARE),
        }
    }
}

/// A job as its watcher has it.
struct Job {
    dir: PathBuf,
    request: Value,
    /// job.json: how it goes, for `corral run` and `corral jobs`.
    state: Value,
}

impl Job {
    fn text(&self, k: &str) -> &str {
        self.request.get(k).str().unwrap_or("")
    }

    fn say(&mut self, fields: Vec<(&str, Value)>) {
        for (k, v) in fields {
            self.state.set(k, v);
        }
        let _ = env::write_private(&self.dir.join("job.json"), self.state.to_json().as_bytes());
    }

    /// Its line in the audit log, when an agent asked for it.
    fn record(&self, entry: Value) {
        // Corral's state was removed meanwhile (uninstalled): nothing is left to write it in.
        if !self.request.get("entry").is_null() && env::state_dir().is_dir() {
            crate::audit::record(entry);
        }
    }

    /// Over before it started.
    fn not_run(&mut self, status: &str, why: &str) {
        let mut e = self.request.get("entry").clone();
        e.set("decision", "not run".into());
        e.set("status", status.into());
        self.record(e);
        self.say(vec![("state", "ended".into()), ("status", "not run".into()), ("why", why.into()), ("ended", now().into())]);
    }

    /// Who asked for it to stop, if anyone: `corral jobs stop` leaves a file that says it.
    fn stopped_by(&self, caller: &Caller) -> Option<String> {
        if let Ok(who) = std::fs::read_to_string(self.dir.join("stop")) {
            return Some(who.trim().to_string());
        }
        caller.stops().then(|| if self.request.get("agent") == &Value::Bool(true) { "agent".into() } else { "user".into() })
    }

    /// Wait for a place among the AT_ONCE that run, in order. None when it was stopped, or
    /// whoever asked for it went away, before there was one.
    fn turn(&mut self, caller: &Caller) -> Option<File> {
        loop {
            if self.stopped_by(caller).is_some() || caller.gone() {
                return None;
            }
            if first_in_line(&dir(), self.text("id"), self.request.get("asked").num().unwrap_or(0.0)) {
                let free = (1..=AT_ONCE).find_map(|n| locked(&dir().join(format!("slot-{n}"))));
                if free.is_some() {
                    return free;
                }
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

/// A lock on `file`, if nobody has it.
fn locked(file: &Path) -> Option<File> {
    let f = File::create(file).ok()?;
    // SAFETY: flock on a file we keep open; released when it closes.
    (unsafe { crate::eval::flock(f.as_raw_fd(), crate::eval::LOCK_EX | crate::eval::LOCK_NB) } == 0).then_some(f)
}

/// Whether somebody watches the job in `jdir`: its watcher holds a lock as long as it lives,
/// which says it whatever else took its process id.
pub(crate) fn watched(jdir: &Path) -> bool {
    let Ok(f) = File::open(jdir.join("watched")) else { return false };
    // SAFETY: as in locked(); shared, so that two who look don't see each other.
    unsafe { crate::eval::flock(f.as_raw_fd(), LOCK_SH | crate::eval::LOCK_NB) != 0 }
}

/// The jobs' records in `dir`: each one's folder and job.json, oldest first.
pub(crate) fn all(dir: &Path) -> Vec<(PathBuf, Value)> {
    let mut jobs: Vec<(PathBuf, Value)> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path())
        .map(|p| { let j = env::read_json(&p.join("job.json")); (p, j) })
        .filter(|(_, j)| !j.get("id").is_null()).collect();
    jobs.sort_by(|(_, a), (_, b)| a.get("asked").num().unwrap_or(0.0).total_cmp(&b.get("asked").num().unwrap_or(0.0)));
    jobs
}

fn first_in_line(dir: &Path, id: &str, asked: f64) -> bool {
    !all(dir).iter().any(|(p, j)| {
        let other = (j.get("asked").num().unwrap_or(0.0), j.get("id").str().unwrap_or(""));
        j.get("state").str() == Some("waiting") && other < (asked, id) && watched(p)
    })
}

/// Jobs that ended more than a day ago, let go.
pub(crate) fn remove_old() {
    for p in std::fs::read_dir(dir()).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()) {
        let old = p.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|t| t.as_secs() > KEPT_SECONDS);
        if old && !watched(&p) {
            let _ = std::fs::remove_dir_all(&p);
        }
    }
}

/// The jobs but `mine` that were running at some moment since `since`, by their ids, as
/// crate::eval::alongside gives the consoles' requests.
pub(crate) fn alongside(mine: Option<&str>, root: Option<&Path>, since: SystemTime) -> Vec<String> {
    alongside_in(&dir(), mine, root, since.duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64()))
}

fn alongside_in(dir: &Path, mine: Option<&str>, root: Option<&Path>, since: f64) -> Vec<String> {
    all(dir).into_iter().filter(|(p, j)| {
        let running = match j.get("state").str() {
            Some("running") => watched(p),
            Some("ended") => !j.get("started").is_null() && j.get("ended").num().is_some_and(|t| t >= since),
            _ => false,
        };
        running && j.get("id").str() != mine && root.is_none_or(|r| j.get("root").str().is_some_and(|d| near(Path::new(d), r)))
    }).filter_map(|(_, j)| j.get("id").str().map(String::from)).collect()
}

/// Whether the log says that a request that ran at the same time left every file as it was:
/// then what changed meanwhile isn't its. One still running, or that couldn't be measured,
/// doesn't say it.
fn wrote_nothing(log: &str, id: &str) -> bool {
    let of_it: Vec<Value> = log.lines().filter(|l| l.contains(id)).filter_map(|l| crate::json::parse(l).ok())
        .filter(|e| e.get("request").str() == Some(id)).collect();
    crate::audit::joined(of_it).last().is_some_and(|e| {
        !matches!(e.get("status").str(), None | Some("timeout" | "running"))
            && ["files", "files_unmeasured", "outside_unread"].iter().all(|k| e.get(k).is_null())
    })
}

/// Whether the job of an audit line still has somebody to record its end.
pub(crate) fn going(e: &Value) -> bool {
    e.get("request").str().filter(|id| !id.contains('/') && !id.starts_with('.')).is_some_and(|id| watched(&dir().join(id)))
}

/// `corral _job ID`: waits for the job's turn, starts it, sees it end and records it.
pub fn watch(args: &[String]) -> Result<(), String> {
    let id = args.first().filter(|i| !i.contains('/') && !i.starts_with('.')).ok_or(usage())?;
    let jdir = dir().join(id);
    let request = env::read_json(&jdir.join("request.json"));
    if request.is_null() {
        return Err(format!("{}: ?", jdir.display()));
    }
    let hold = File::create(jdir.join("watched")).map_err(|e| e.to_string())?;
    // SAFETY: as in locked(); whoever looks at it lets go at once.
    unsafe { crate::eval::flock(hold.as_raw_fd(), crate::eval::LOCK_EX) };
    // SAFETY: `corral run` left it open for this process, under this number.
    let input = args.get(1).and_then(|n| n.parse().ok()).map(|n| unsafe { OwnedFd::from_raw_fd(n) })
        // This one closes by itself in the programs started from here: R or Python gets it
        // as its input, and no other way.
        .and_then(|fd| fd.try_clone().ok());
    let caller = Caller::listen();
    let state = ["id", "lang", "command", "purpose", "cwd", "root", "output", "sensitive", "keep", "agent", "agent_pane", "asked"].iter()
        .fold(Value::obj(), |mut s, k| { s.set(k, request.get(k).clone()); s });
    let mut job = Job { dir: jdir, request, state };
    job.say(vec![("state", "waiting".into())]);
    let Some(slot) = job.turn(&caller) else {
        match job.stopped_by(&caller) {
            Some(_) => job.not_run("stopped", tr("stopped before its turn came: it didn't run", "detenido antes de que le tocara: no corrió")),
            None => job.not_run("abandoned", tr("whoever asked for it went away before its turn came: it didn't run", "quien lo pidió se fue antes de que le tocara: no corrió")),
        }
        return Ok(());
    };
    job.say(vec![("state", "starting".into())]);
    see_through(&mut job, &caller, slot, input);
    Ok(())
}

/// The R profile R would read by itself, which r/verify.R then reads in its place.
fn r_profile(cwd: &Path) -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("R_PROFILE_USER") {
        return Some(PathBuf::from(p)).filter(|p| p.is_file());
    }
    [cwd.join(".Rprofile"), env::home().join(".Rprofile")].into_iter().find(|p| p.is_file())
}

/// The command that runs it: Rscript's or python's, with Corral's r/verify.R or
/// py/verify.py noting what it does. `copy`: the script as it was judged, which runs in its
/// place and under its name.
fn command(request: &Value, copy: Option<&Path>, result: &Path) -> Result<Command, String> {
    let text = |k: &str| request.get(k).str().unwrap_or("").to_string();
    let (cwd, run) = (PathBuf::from(text("cwd")), text("run"));
    let args = request.get("args").arr().iter().filter_map(|a| a.str().map(String::from));
    let mut c;
    if text("lang") == "r" {
        let rscript = crate::versions::rscript().or_else(|| env::which("Rscript"))
            .ok_or(tr("R isn't installed (corral versions r)", "R no está instalado (corral versions r)"))?;
        c = Command::new(rscript);
        match copy {
            Some(copy) => c.arg(copy).env("VERIFY_SCRIPT", &run),
            None => c.arg(&run),
        };
        c.args(args).env("R_PROFILE_USER", env::repo().join("r/verify.R"));
        if let Some(p) = r_profile(&cwd) {
            c.env("VERIFY_PROFILE", p);
        }
    } else {
        let offline = [Path::new(&text("root")), &cwd.join(&run)].into_iter().any(|p| crate::profile::local_only(Some(p)));
        c = crate::verify::fresh_python(&cwd, offline)?;
        // Its output as it prints it, not when a file's buffer fills.
        c.arg(env::repo().join("py/verify.py")).arg(&run).arg(result).args(args).env("PYTHONUNBUFFERED", "1");
        if request.get("inline") == &Value::Bool(true) {
            c.env("VERIFY_INLINE", "1");
        }
        if let Some(copy) = copy {
            c.env("VERIFY_SOURCE", copy);
        }
    }
    c.env("VERIFY_RESULT", result).env("VERIFY_PATHS", "1").current_dir(&cwd);
    let keep = crate::kept::names_in(request.get("keep"));
    if !keep.is_empty() {
        c.env("VERIFY_KEEP", keep.join(","));
    }
    Ok(c)
}

/// Its turn came: run it to its end, and record what it did. `slot` is its place among the
/// ones that run, which the next one takes as soon as this one's process ends.
fn see_through(job: &mut Job, caller: &Caller, slot: File, input: Option<OwnedFd>) {
    let (cwd, root, lang) = (PathBuf::from(job.text("cwd")), PathBuf::from(job.text("root")), job.text("lang").to_string());
    let script = cwd.join(job.text("run"));
    // What runs is a copy, and the script that was judged: the popup and the queue can take
    // minutes, and R reads a file as it runs it.
    let copy = if job.request.get("inline") == &Value::Bool(true) {
        None
    } else {
        let copy = job.dir.join("run").join(script.file_name().unwrap_or_default());
        let made = std::fs::create_dir_all(job.dir.join("run")).and_then(|()| std::fs::copy(&script, &copy));
        if let Err(e) = made {
            return job.not_run("couldn't start", &trf!("it couldn't start: {}: {e}", "no pudo partir: {}: {e}", script.display()));
        }
        if job.request.get("sha256").str().is_some_and(|sha| crate::files::sha256_file(&copy).as_deref() != Some(sha)) {
            return job.not_run("script changed", tr("the script changed since it was asked for, so it didn't run: run it again",
                                                    "el script cambió desde que se pidió, así que no corrió: vuelve a correrlo"));
        }
        Some(copy)
    };
    let code = std::fs::read_to_string(copy.as_deref().unwrap_or(&script)).unwrap_or_default();
    // It deletes without asking for being the same as when you said yes: it has to be still,
    // with what it loads and reads, now that its turn came.
    if let Some(mark) = job.request.get("mark").str() {
        let args: Vec<String> = job.request.get("args").arr().iter().filter_map(|a| a.str().map(String::from)).collect();
        if mark_of_deletes(&lang, &args, &script_path(&cwd, job.text("run")), &code, &cwd, &environment()).as_deref() != Some(mark) {
            return job.not_run("script changed", tr("a file the script loads or reads changed since it was asked for, so it didn't run: run it again",
                                                    "un archivo que el script carga o lee cambió desde que se pidió, así que no corrió: vuelve a correrlo"));
        }
    }
    let sessions: Vec<PathBuf> = job.request.get("sessions").arr().iter().filter_map(|s| s.str().map(PathBuf::from)).collect();
    let since = SystemTime::now();
    let listed = (root.clone(), crate::files::list_in_session(&dir(), None, &root, LIST_BUDGET));
    let before = crate::elsewhere::before_job(&dir(), &sessions, &code, &lang, &root);

    // What may have changed while it waited, and while its files were listed.
    if job.stopped_by(caller).is_some() {
        return job.not_run("stopped", tr("stopped before it started: it didn't run", "detenido antes de partir: no corrió"));
    }
    if caller.gone() {
        return job.not_run("abandoned", tr("whoever asked for it went away before it started: it didn't run", "quien lo pidió se fue antes de que partiera: no corrió"));
    }
    let entry = job.request.get("entry");
    if !entry.is_null() {
        let open = sessions.iter().map(|d| (d.clone(), env::read_json(&d.join("meta.json")))).filter(|(_, m)| !m.is_null());
        let now = rules(copy.is_some().then_some(script.as_path()), &cwd, &root, open);
        if crate::profile::tightened(entry.get("access").str().unwrap_or("off"), job.text("output"), entry.get("sensitive") == &Value::Bool(true), &now) {
            return job.not_run("rules changed", tr("the rules for agents became stricter while it waited, so it didn't run: run it again to have it judged by them",
                                                   "las reglas para los agentes se hicieron más estrictas mientras esperaba, así que no corrió: vuelve a correrlo para que se juzgue con ellas"));
        }
    }

    let result = job.dir.join("result.json");
    let keep: Vec<String> = crate::kept::names_in(job.request.get("keep")).into_iter().map(String::from).collect();
    if !keep.is_empty() {
        env::make_private(&crate::kept::folder(&job.dir));
    }
    let files = || -> std::io::Result<(File, File)> {
        let out = env::append_private(&job.dir.join("out.log"))?;
        let err = if job.request.get("together") == &Value::Bool(true) { out.try_clone()? } else { env::append_private(&job.dir.join("err.log"))? };
        Ok((out, err))
    };
    let started = files().map_err(|e| e.to_string()).and_then(|(out, err)| {
        let mut c = command(&job.request, copy.as_deref(), &result)?;
        // Its own group, with what it starts: stopping it stops them too.
        c.stdin(input.map_or_else(Stdio::null, Stdio::from)).stdout(out).stderr(err).process_group(0);
        c.spawn().map_err(|e| e.to_string())
    });
    let mut child = match started {
        Ok(c) => c,
        Err(e) => return job.not_run("couldn't start", &trf!("it couldn't start: {e}", "no pudo partir: {e}")),
    };
    let group = child.id() as i32;
    let start = Instant::now();
    let mut entry = job.request.get("entry").clone();
    entry.set("status", "running".into());
    job.record(entry.clone());
    job.say(vec![("state", "running".into()), ("started", now().into()), ("group", f64::from(group).into())]);

    let mut stopped: Option<(String, Instant)> = None;
    let exit = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {}
            Err(_) => break None,
        }
        match &stopped {
            None => if let Some(who) = job.stopped_by(caller) {
                env::kill_group(group, SIGTERM);
                stopped = Some((who, Instant::now()));
            },
            Some((_, at)) if at.elapsed() > STOP_WAIT => {
                env::kill_group(group, SIGKILL);
            }
            Some(_) => {}
        }
        pause(start);
    };
    if stopped.is_some() {
        // What it had started goes with it.
        env::kill_group(group, SIGKILL);
    }
    drop(slot);

    let outcome = env::read_json(&result);
    let status = if stopped.is_some() {
        "stopped"
    } else if exit.is_some_and(|e| e.success()) {
        "ok"
    } else {
        "error"
    };
    let mut end = crate::eval::end_line(&entry);
    end.set("job", true.into());
    end.set("status", status.into());
    // Killed by a signal, it has the code a shell gives it.
    if let Some(code) = exit.and_then(|e| e.code().or(e.signal().map(|s| 128 + s))) {
        end.set("exit", f64::from(code).into());
    }
    if let Some((who, _)) = &stopped {
        end.set("stopped_by", who.as_str().into());
    }
    if caller.gone() {
        end.set("waiter", "gone".into());
    }
    end.set("seconds", ((start.elapsed().as_secs_f64() * 10.0).round() / 10.0).into());
    let learned: Vec<String> = outcome.get("paths").arr().iter().filter_map(|p| p.str().map(String::from)).collect();
    let found = crate::elsewhere::changed_in_job(&before, &dir(), &root, &learned, since);
    let mut facts = crate::eval::with_elsewhere(crate::eval::file_facts_in(&dir(), None, Some(&listed), LIST_BUDGET), found);
    let logs: Vec<&str> = job.request.get("logs").arr().iter().filter_map(|l| l.str()).collect();
    let mut wrote: Vec<Value> = facts.iter().find(|(k, _)| *k == "files").map(|(_, f)| f.arr().to_vec()).unwrap_or_default();
    if !logs.is_empty() {
        let whole = |f: &Value| root.join(f.get("path").str().unwrap_or(""));
        let ids = crate::elsewhere::in_parallel(wrote.iter().map(whole).collect(), Instant::now() + crate::elsewhere::JOB_BUDGET, |p| std::fs::metadata(p).ok().map(|m| file_id(&m)));
        let its: Vec<PathBuf> = ids.into_iter().filter(|(_, id)| id.as_ref().and_then(Option::as_deref).is_some_and(|id| logs.contains(&id))).map(|(p, _)| p).collect();
        wrote.retain(|f| !its.contains(&whole(f)));
    }
    facts.retain(|(k, _)| *k != "files");
    if !wrote.is_empty() {
        facts.push(("files", Value::Arr(wrote.clone())));
        let outside = wrote.iter().any(|f| f.get("path").str().is_some_and(|p| p.starts_with('/')));
        let near_to = (!outside).then_some(root.as_path());
        let mut others = crate::eval::alongside(&env::state_dir().join("sessions"), None, near_to, since);
        others.extend(alongside(Some(job.text("id")), near_to, since));
        let log = if others.is_empty() { String::new() } else { crate::turn::tail(&crate::audit::file(), 4 << 20) };
        others.retain(|id| !wrote_nothing(&log, id));
        if !others.is_empty() {
            facts.push(("alongside", Value::Arr(others.into_iter().map(Value::from).collect())));
        }
    }
    for (k, v) in facts.into_iter().chain(crate::eval::runtime_facts(&outcome)) {
        end.set(k, v);
    }
    let (kept, not_kept) = crate::kept::of(&outcome, &keep, &lang, stopped.is_some());
    if kept.is_empty() {
        let _ = std::fs::remove_dir_all(crate::kept::folder(&job.dir));
    }
    for (k, list) in [("kept", &kept), ("not_kept", &not_kept)].into_iter().filter(|(_, l)| !l.is_empty()) {
        end.set(k, Value::Arr(list.iter().map(|o| o.get("name").clone()).collect()));
    }
    let printed: u64 = ["out.log", "err.log"].iter().filter_map(|f| std::fs::metadata(job.dir.join(f)).ok()).map(|m| m.len()).sum();
    end.set("printed_chars", (printed as f64).into());
    let _ = env::write_private(&job.dir.join("end.json"), end.to_json().as_bytes());
    job.say(vec![
        ("state", "ended".into()), ("status", status.into()), ("ended", now().into()),
        ("exit", end.get("exit").clone()), ("seconds", end.get("seconds").clone()),
        ("files", ((wrote.len() as f64) + end.get("files_more").num().unwrap_or(0.0) + end.get("outside_more").num().unwrap_or(0.0)).into()),
        ("objects", Value::Arr(crate::verify::objects(&outcome))),
        ("kept", Value::Arr(kept)), ("not_kept", Value::Arr(not_kept)),
    ]);
    if job.text("output") == "review" {
        while !caller.gone() && caller.shared().is_none() {
            std::thread::sleep(Duration::from_millis(20));
        }
        end.set("shared", caller.shared().unwrap_or(false).into());
    }
    job.record(end);
}

// ---- corral jobs

/// How long, as a person says it.
pub(crate) fn lasted(seconds: f64) -> String {
    let s = seconds.max(0.0).round() as u64;
    match s {
        0..=59 => format!("{s} s"),
        60..=3599 => format!("{} min {} s", s / 60, s % 60),
        _ => format!("{} h {} min", s / 3600, s % 3600 / 60),
    }
}

/// A job's state for whoever looks: one nobody watches any more has no known end.
pub(crate) fn state_of(p: &Path, j: &Value) -> &'static str {
    match j.get("state").str() {
        Some("ended") => match j.get("status").str() { Some("ok") => "ok", Some("error") => "error", Some("stopped") => "stopped", _ => "not run" },
        _ if !watched(p) => "lost",
        Some("waiting") => "waiting",
        // Its turn came: its files are listed, and it starts.
        _ => "running",
    }
}

pub(crate) fn state_words(state: &str) -> &'static str {
    match state {
        "ok" => tr("ended", "terminó"),
        "error" => "error",
        "stopped" => tr("stopped", "detenido"),
        "not run" => tr("didn't run", "no corrió"),
        "running" => tr("running", "corriendo"),
        "waiting" => tr("waiting", "esperando"),
        _ => tr("lost", "perdido"),
    }
}

pub(crate) fn seconds_of(j: &Value, state: &str) -> Option<f64> {
    match state {
        "running" => Some(j.get("started").num().map_or(0.0, |t| now() - t)),
        "waiting" => j.get("asked").num().map(|t| now() - t),
        _ => j.get("seconds").num(),
    }
}

pub fn jobs(args: &[String]) -> Result<(), String> {
    remove_old();
    match args.first().map(String::as_str) {
        // From the palette, nobody reads what it prints: the same list, in a window.
        None if std::env::var_os("HERDR_PLUGIN_ID").is_some() => crate::vars::open_popup("jobs", &[]),
        None => list(false),
        Some("--json") if args.len() == 1 => list(true),
        Some("show") => {
            let (split, ids): (Vec<&String>, Vec<&String>) = args[1..].iter().partition(|a| *a == "--split");
            match ids.as_slice() {
                [] | [_] if ids.iter().all(|i| !i.starts_with('-')) => show(ids.first().map(|i| i.as_str()), !split.is_empty()),
                _ => Err(jobs_usage().into()),
            }
        }
        Some("stop") if args.len() <= 2 => stop(args.get(1).map(String::as_str)),
        Some("-h" | "--help") => {
            println!("{}", jobs_usage());
            Ok(())
        }
        _ => Err(jobs_usage().into()),
    }
}

/// What a job runs, in a line: its command without `corral run` and what it keeps, which
/// is said apart, or its code.
pub(crate) fn what_of(j: &Value) -> String {
    let what = j.get("command").str().unwrap_or("").trim();
    let keep = format!("corral run --keep {} ", crate::kept::names_in(j.get("keep")).join(","));
    crate::term::visible(&what.replacen(&keep, "", 1).replacen("corral run ", "", 1).replace('\n', " ⏎ "), false).0
}

pub(crate) fn lang_of(j: &Value) -> &'static str {
    if j.get("lang").str() == Some("python") { "Python" } else { "R" }
}

/// How many files it wrote, to go after something else; empty for none.
pub(crate) fn files_of(j: &Value) -> String {
    match j.get("files").num() {
        Some(1.0) => tr(" · 1 file", " · 1 archivo").to_string(),
        Some(n) if n > 0.0 => trf!(" · {n} files", " · {n} archivos"),
        _ => String::new(),
    }
}

/// Refuse a job's output to an agent whose rules keep it back: it can hold the values they
/// don't let it see, and an agent can read a pane too.
pub(crate) fn not_for_agents(job: &Value) {
    if by_agent() && job.get("output").str() != Some("full") {
        stopped_here(&[tr("the user's rules keep this job's output from agents: ask them what it printed",
                          "las reglas del usuario no dejan que los agentes vean la salida de este trabajo: pregúntale qué imprimió")]);
    }
}

/// `corral jobs show`: what a job prints, here or in a pane of its own.
fn show(given: Option<&str>, split: bool) -> Result<(), String> {
    let jobs = all(&dir());
    let (jdir, job) = match given {
        Some(g) if !jobs.iter().any(|(_, j)| j.get("id").str().is_some_and(|i| i.starts_with(g))) => {
            return Err(trf!("no job of the last day is called {g} (corral jobs)", "ningún trabajo del último día se llama {g} (corral jobs)"));
        }
        Some(_) => which(&jobs, given)?,
        None => jobs.last().ok_or(tr("no jobs in the last day", "no hay trabajos en el último día"))?,
    };
    not_for_agents(job);
    if split {
        return crate::jobs_window::split(job.get("id").str().unwrap_or(""));
    }
    crate::jobs_window::follow(jdir);
    Ok(())
}

fn list(json: bool) -> Result<(), String> {
    let jobs = all(&dir());
    let agent = by_agent();
    if json {
        let out = jobs.iter().map(|(p, j)| {
            let state = state_of(p, j);
            let mut v = ["id", "lang", "command", "purpose", "root", "agent_pane", "exit", "files"].iter()
                .fold(Value::obj(), |mut v, k| { if !j.get(k).is_null() { v.set(k, j.get(k).clone()); } v });
            v.set("state", state.into());
            if let Some(s) = seconds_of(j, state) {
                v.set("seconds", ((s * 10.0).round() / 10.0).into());
            }
            v.set("mine", is_mine(j, agent).into());
            if crate::kept::folder(p).is_dir() && !j.get("kept").arr().is_empty() {
                v.set("kept", Value::Arr(crate::kept::names_in(j.get("kept")).into_iter().map(Value::from).collect()));
            }
            // Its output can hold the values the rules keep from an agent.
            if !agent || j.get("output").str() == Some("full") {
                v.set("output", p.join("out.log").display().to_string().into());
            }
            v
        }).collect();
        println!("{}", Value::Arr(out).to_json());
        return Ok(());
    }
    if jobs.is_empty() {
        println!("{}", tr("No jobs in the last day. corral run SCRIPT starts one.", "No hay trabajos en el último día. corral run SCRIPT inicia uno."));
        return Ok(());
    }
    let mut live = false;
    for (p, j) in &jobs {
        let state = state_of(p, j);
        live |= matches!(state, "running" | "waiting");
        println!("{}  {:<10} {:>12}  {:<6}  {}{}{}", j.get("id").str().unwrap_or(""), state_words(state),
                 seconds_of(j, state).map(lasted).unwrap_or_default(), lang_of(j), crate::term::clip(&what_of(j), 70), files_of(j), crate::kept::after(p, j));
        if let Some(why) = j.get("purpose").str() {
            println!("{:15}{}", "", crate::term::visible(why, false).0);
        }
    }
    if live {
        println!("\n{}", tr("corral jobs show ID gives what one prints, as it comes; corral jobs stop ID stops it.",
                             "corral jobs show ID muestra lo que imprime uno, a medida que llega; corral jobs stop ID lo detiene."));
    }
    Ok(())
}

/// Whether whoever asks may stop it: you, any; an agent, the ones its pane started.
fn is_mine(j: &Value, agent: bool) -> bool {
    started_from(j, agent, std::env::var("HERDR_PANE_ID").ok().filter(|p| !p.is_empty()).as_deref())
}

/// One outside herdr has no pane: it stops what agents outside herdr started.
fn started_from(j: &Value, agent: bool, pane: Option<&str>) -> bool {
    !agent || j.get("agent") == &Value::Bool(true) && j.get("agent_pane").str() == pane
}

/// The job `given` names among those that can be stopped: its id, or the start of one; with
/// none given, the only one there is.
fn which<'a>(jobs: &'a [(PathBuf, Value)], given: Option<&str>) -> Result<&'a (PathBuf, Value), String> {
    let found: Vec<&(PathBuf, Value)> = jobs.iter().filter(|(_, j)| given.is_none_or(|g| j.get("id").str().is_some_and(|i| i.starts_with(g)))).collect();
    let ids = || found.iter().filter_map(|(_, j)| j.get("id").str()).collect::<Vec<_>>().join(", ");
    match found.as_slice() {
        [one] => Ok(one),
        [] if given.is_some() => Err(trf!("no job running or waiting is called {} (corral jobs)", "ningún trabajo en curso o en espera se llama {} (corral jobs)", given.unwrap_or(""))),
        [] => Err(tr("no job is running or waiting", "no hay trabajos corriendo ni esperando").into()),
        _ => Err(trf!("say which: {}", "di cuál: {}", ids())),
    }
}

/// Whether `pid` is still a process of the job in `jdir`, and not another one that got its
/// number: Corral started it with the job's result file in its words or its environment.
fn is_its(pid: i32, jdir: &Path) -> bool {
    let mark = jdir.join("result.json").display().to_string();
    crate::os::args(pid).into_iter().chain(crate::os::environ(pid)).flatten().any(|w| w.ends_with(&mark))
}

fn stop(given: Option<&str>) -> Result<(), String> {
    let agent = by_agent();
    let going: Vec<(PathBuf, Value)> = all(&dir()).into_iter()
        .filter(|(p, j)| matches!(state_of(p, j), "running" | "waiting") || lost_but_running(p, j)).collect();
    let mine: Vec<(PathBuf, Value)> = going.iter().filter(|(_, j)| is_mine(j, agent)).cloned().collect();
    let (jdir, job) = match which(&mine, given) {
        Ok(found) => found.clone(),
        // There, but not this agent's to stop.
        Err(_) if agent && given.is_some() && which(&going, given).is_ok() => {
            return Err(tr("that job isn't yours: an agent stops only the ones it started. Ask the user, who can stop any with corral jobs stop",
                          "ese trabajo no es tuyo: un agente detiene solo los que inició. Pídeselo al usuario, que puede detener cualquiera con corral jobs stop").into());
        }
        Err(e) => return Err(e),
    };
    println!("{}", stop_job(&jdir, &job, agent)?);
    Ok(())
}

/// Stop a job that runs or waits, and say how it went.
pub(crate) fn stop_job(jdir: &Path, job: &Value, agent: bool) -> Result<String, String> {
    let id = job.get("id").str().unwrap_or("").to_string();
    if lost_but_running(jdir, job) {
        let group = job.get("group").num().unwrap_or(0.0) as i32;
        env::kill_group(group, SIGTERM);
        let start = Instant::now();
        while is_its(group, jdir) && start.elapsed() < STOP_WAIT {
            std::thread::sleep(Duration::from_millis(20));
        }
        if is_its(group, jdir) {
            env::kill_group(group, SIGKILL);
        }
    } else {
        env::write_private(&jdir.join("stop"), if agent { b"agent" } else { b"user" }).map_err(|e| e.to_string())?;
        let start = Instant::now();
        while watched(jdir) {
            if start.elapsed() > STOP_WAIT + Duration::from_secs(15) {
                return Err(trf!("{id} was asked to stop and hasn't yet (corral jobs)", "se le pidió a {id} que se detenga y todavía no lo hace (corral jobs)"));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    // It may have ended by itself just before.
    let how = state_of(jdir, &env::read_json(&jdir.join("job.json")));
    Ok(match how {
        "ok" | "error" => trf!("{id} had already ended", "{id} ya había terminado"),
        "not run" => trf!("{id} was waiting: it won't run", "{id} estaba esperando: no va a correr"),
        _ => trf!("{id} stopped; the files it had written stay as they are", "{id} detenido; los archivos que ya había escrito quedan como están"),
    })
}

/// Whether a job goes on with nobody watching it (its watcher was killed).
pub(crate) fn lost_but_running(p: &Path, j: &Value) -> bool {
    state_of(p, j) == "lost" && j.get("group").num().is_some_and(|g| is_its(g as i32, p))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(words: &[&str]) -> Result<Option<Asked>, String> {
        parse(&words.iter().map(|w| w.to_string()).collect::<Vec<_>>(), || Some("1 + 1\n".into()), || "r")
    }

    /// The mark of a job's deletes: the same while it is the same run, another when its code, its
    /// folder, a variable, an argument or a script it loads is.
    #[test]
    fn a_jobs_deletes_are_marked_by_all_it_is_told() {
        let dir = crate::testdir::Gone::empty(std::env::temp_dir().join(format!("corral-job-deletes-{}", std::process::id())));
        let top = std::fs::canonicalize(&*dir).unwrap();
        for d in ["one", "two"] {
            std::fs::create_dir_all(top.join(d).join("R")).unwrap();
            std::fs::write(top.join(d).join("R/paths.R"), "OUT <- file.path('out', Sys.getenv('WEEK'))\n").unwrap();
            std::fs::write(top.join(d).join("config.py"), "import os\nOUT = os.environ['WEEK']\n").unwrap();
        }
        const R: &str = "source('R/paths.R')\nfirm <- Sys.getenv('REGISTER') == '1'\nold <- list.files(OUT)\nunlink(old)\n";
        const PY: &str = "import os\nfrom config import OUT\nfirm = os.getenv('REGISTER') == '1'\nos.remove(OUT)\n";
        for (name, code, loaded, other) in [("weekly.R", R, "R/paths.R", "OUT <- '.'\n"), ("weekly.py", PY, "config.py", "OUT = '.'\n")] {
            let mark = |folder: &str, code: &str, args: &[&str], set: &[(&str, &str)]| {
                let cwd = top.join(folder);
                let a = asked(&[&[name], args].concat()).unwrap().unwrap();
                let set: Vec<(String, String)> = set.iter().map(|(n, v)| (n.to_string(), v.to_string())).collect();
                mark_of_deletes(a.lang, &a.args, &cwd.join(name), code, &cwd, &set)
            };
            let first = mark("one", code, &[], &[("WEEK", "1")]);
            assert!(first.is_some());
            assert_eq!(mark("one", code, &[], &[("OTHER", "x"), ("WEEK", "1")]), first);
            for (folder, code, args, set) in [("two", code, &[][..], &[("WEEK", "1")][..]), ("one", code, &["x"], &[("WEEK", "1")]), ("one", code, &[], &[("WEEK", "2")]),
                                              ("one", code, &[], &[("WEEK", "1"), ("REGISTER", "1")]), ("one", code, &[], &[]), ("one", &format!("{code}x = 1\n"), &[], &[("WEEK", "1")])] {
                let other = mark(folder, code, args, set);
                assert!(other.is_some() && other != first, "{folder} {code} {args:?} {set:?}");
            }
            std::fs::write(top.join("one").join(loaded), other).unwrap();
            assert_ne!(mark("one", code, &[], &[("WEEK", "1")]), first);
        }
    }


    #[test]
    fn a_script_is_the_file_its_path_leads_to() {
        let base = std::env::temp_dir().join(format!("corral-job-path-{}", std::process::id()));
        let (cwd, common) = (base.join("project"), base.join("common"));
        std::fs::create_dir_all(&cwd).unwrap();
        std::fs::create_dir_all(common.join("scripts")).unwrap();
        std::os::unix::fs::symlink(common.join("scripts"), cwd.join("shared")).unwrap();
        for f in [common.join("fit.R"), common.join("both.R"), cwd.join("both.R"), cwd.join("a.R")] {
            std::fs::write(f, "1").unwrap();
        }
        let common = std::fs::canonicalize(&common).unwrap();
        // Above where the link leads, not above the link.
        assert_eq!(script_path(&cwd, "shared/../fit.R"), common.join("fit.R"));
        assert_eq!(script_path(&cwd, "shared/../both.R"), common.join("both.R"));
        assert_eq!(script_path(&cwd, "./a.R"), cwd.join("a.R"));
        assert_eq!(script_path(&cwd, "../project/a.R"), cwd.join("a.R"));
        assert_eq!(script_path(&cwd, "nothing.R"), cwd.join("nothing.R"));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_long_log_is_read_without_holding_it() {
        let d = std::env::temp_dir().join(format!("corral-job-log-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let (out, err) = (d.join("out.log"), d.join("err.log"));
        std::fs::write(&out, "uno\ndos\n").unwrap();
        std::fs::write(&err, "aviso\n").unwrap();
        let p = Printed::read(&[&out, &err, &d.join("none.log")]);
        assert_eq!((p.lines, p.text().as_str()), (3, "uno\ndos\naviso\n"));
        std::fs::write(&out, format!("first\n{}", "ñandú €\n".repeat(200_000))).unwrap();
        std::fs::write(&err, "last").unwrap();
        let p = Printed::read(&[&out, &err]);
        assert_eq!(p.lines, 200_001);
        assert!(p.start.len() + p.end.len() <= 2 * REVIEW_BYTES);
        let shown = crate::eval::clip_output(&p.text(), REVIEW_CHARS, None);
        assert!(shown.starts_with("first\nñandú €\n") && shown.ends_with("ñandú €\nlast"), "{shown}");
        assert!(!shown.contains('\u{fffd}') && !shown.contains("out.log"));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// What a script is told by environment variables goes before its command, as a shell
    /// sets them: a rehearsal and the run that registers it are the same script. Not what
    /// every process has, nor a secret's value.
    #[test]
    fn the_variables_a_script_reads_are_in_its_command() {
        let key = format!("DB_{}", "PASSWORD");
        let set = |n: &str| match n {
            "REGISTER" => Some("1".to_string()),
            "OUT" => Some("results/week 51.rds".into()),
            "EMPTY" => Some(String::new()),
            "HOME" | "XDG_CONFIG_HOME" | "LC_TIME" => Some("/home/ana".into()),
            "WAREHOUSE" => Some(format!("postgres://ana:{}@db.example.org/clinic", "hunter2")),
            "SITE" => Some("https://example.org/@ana".into()),
            "LONG" => Some("ñ".repeat(200)),
            "LINES" => Some("a\nb".into()),
            "DB_PASS" => Some("hunter2".into()),
            "SERVICE" => Some(format!("svc_{}", "a1B2".repeat(8))),
            "BOARD" => Some("results/board_network_2026-12-21_final.RDS".into()),
            n if n == key => Some("hunter2".into()),
            _ => None,
        };
        let names = |l: &[&str]| l.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        let vars = set_for(names(&["REGISTER", "DRY_RUN", "EMPTY", "HOME", "XDG_CONFIG_HOME", "LC_TIME", "OUT", "WAREHOUSE", "SITE", "LINES", "DB_PASS", "SERVICE", "BOARD", &key]), set);
        assert_eq!(vars, ["REGISTER=1".to_string(), "OUT='results/week 51.rds'".into(), "WAREHOUSE=…".into(), "SITE=https://example.org/@ana".into(),
                          "LINES='a b'".into(), "DB_PASS=…".into(), "SERVICE=…".into(), "BOARD=results/board_network_2026-12-21_final.RDS".into(), format!("{key}=…")]);
        assert_eq!(set_for(names(&["LONG"]), set), [format!("LONG='{}…'", "ñ".repeat(VALUE_MOST))]);
        let mut a = asked(&["weekly.R", "2026"]).unwrap().unwrap();
        a.variables = vars[..2].to_vec();
        assert_eq!(a.command(), "REGISTER=1 OUT='results/week 51.rds' corral run weekly.R 2026");
    }

    /// A password goes without its value whatever its variable is called, and what only looks
    /// like one keeps it.
    #[test]
    fn a_password_s_variable_is_named_without_its_value() {
        for name in ["DB_PW", "PGPW", "pw", "DB_PW_2026", "DB_PSW", "CLAVE_BASE", "CONTRASENA", "contraseña"] {
            assert!(may_be_secret(name, "hunter2"), "{name}");
        }
        for name in ["REGISTER", "PWR_LEVEL", "UPWARD", "SPWN", "YEAR"] {
            assert!(!may_be_secret(name, "1"), "{name}");
        }
    }

    /// The script's own arguments are its own, --help and -e among them; code is given with
    /// -e or on the input.
    #[test]
    fn what_follows_the_script_is_the_scripts() {
        let a = asked(&["--why", "Draws the maps", "scripts/maps.R", "--help", "-e", "x y"]).unwrap().unwrap();
        assert_eq!((a.lang, a.script.as_deref(), a.purpose.as_deref()), ("r", Some("scripts/maps.R"), Some("Draws the maps")));
        assert_eq!(a.args, ["--help", "-e", "x y"]);
        assert_eq!(a.command(), "corral run scripts/maps.R --help -e 'x y'");
        assert_eq!(asked(&["fit.py"]).unwrap().unwrap().lang, "python");
        assert_eq!(asked(&["--lang", "python", "fit"]).unwrap().unwrap().lang, "python");
        let a = asked(&["-e", "x <- 1", "-e", "x", "one"]).unwrap().unwrap();
        assert_eq!((a.lang, a.script, a.code.as_str(), a.args), ("r", None, "x <- 1\nx", vec!["one".to_string()]));
        let a = asked(&["--lang", "python", "-", "one"]).unwrap().unwrap();
        assert_eq!((a.lang, a.code.as_str(), a.args), ("python", "1 + 1\n", vec!["one".to_string()]));
        assert_eq!(asked(&[]).unwrap().unwrap().code, "1 + 1\n");
        // Code without --lang is in the language of the console in view; a script's, its own.
        let in_python = |words: &[&str]| parse(&words.iter().map(|w| w.to_string()).collect::<Vec<_>>(), || Some("1 + 1\n".into()), || "python").unwrap().unwrap().lang;
        assert_eq!((in_python(&["-e", "1"]), in_python(&[]), in_python(&["--lang", "r", "-e", "1"]), in_python(&["fit.R"])), ("python", "python", "r", "r"));
        // Before the script, what to keep is Corral's; after it, the script's.
        let a = asked(&["--keep", "fit,sales", "--keep", "fit", "fit.R", "--keep", "x"]).unwrap().unwrap();
        assert_eq!((a.keep.join(" ").as_str(), a.command().as_str()), ("fit sales", "corral run --keep fit,sales fit.R --keep x"));
        assert_eq!(asked(&["--lang", "python", "--keep", "df", "-e", "df = 1"]).unwrap().unwrap().keep, ["df"]);
        assert_eq!(asked(&["--help"]), Ok(None));
        for wrong in [&["report.qmd"][..], &["--lang", "sql", "a.R"], &["--bogus", "a.R"], &["-e"], &["-e", "  "], &["--keep", "a/b", "a.R"], &["--keep", "a.b", "a.py"], &["--keep"]] {
            assert!(asked(wrong).is_err(), "{wrong:?}");
        }
    }

    /// Jobs wait in the order they were asked for, and one whose watcher died keeps nobody
    /// waiting. What ran at the same time is told from the jobs' own times.
    #[test]
    fn jobs_wait_in_order_and_know_who_ran_meanwhile() {
        let base = crate::testdir::Gone(std::env::temp_dir().join(format!("corral-jobs-{}", std::process::id())));
        let mut held = Vec::new();
        let mut job = |id: &str, asked: f64, watched: bool, more: &str| {
            let d = base.0.join(id);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("job.json"), format!(r#"{{"id":"{id}","asked":{asked},"root":"/p/a","agent_pane":"w1:p2","agent":true{more}}}"#)).unwrap();
            let f = File::create(d.join("watched")).unwrap();
            if watched {
                // SAFETY: flock on a file this test keeps open.
                assert_eq!(unsafe { crate::eval::flock(f.as_raw_fd(), crate::eval::LOCK_EX | crate::eval::LOCK_NB) }, 0);
                held.push(f);
            }
        };
        job("a", 1.0, false, r#","state":"waiting""#);
        job("b", 2.0, true, r#","state":"waiting""#);
        job("c", 3.0, true, r#","state":"waiting""#);
        job("running", 0.5, true, r#","state":"running","started":10"#);
        job("lost", 0.6, false, r#","state":"running","started":11"#);
        job("before", 0.7, false, r#","state":"ended","status":"ok","started":12,"ended":20"#);
        job("during", 0.8, false, r#","state":"ended","status":"error","started":13,"ended":40"#);
        job("never", 0.9, false, r#","state":"ended","status":"not run","ended":41"#);
        assert!(first_in_line(&base.0, "b", 2.0) && !first_in_line(&base.0, "c", 3.0));
        assert_eq!(alongside_in(&base.0, None, Some(Path::new("/p")), 30.0), ["running", "during"]);
        assert_eq!(alongside_in(&base.0, Some("running"), None, 30.0), ["during"]);
        assert!(alongside_in(&base.0, None, Some(Path::new("/other")), 30.0).is_empty());
        let jobs = all(&base.0);
        let states: Vec<&str> = jobs.iter().map(|(p, j)| state_of(p, j)).collect();
        assert_eq!(states, ["running", "lost", "ok", "error", "not run", "lost", "waiting", "waiting"]);
        // One is named by the start of its id; with no name, only when there is one.
        assert_eq!(which(&jobs, Some("dur")).unwrap().1.get("id").str(), Some("during"));
        assert!(which(&jobs, Some("zz")).is_err() && which(&jobs, None).is_err() && which(&[], None).is_err());
        // An agent stops what its pane started; you, any.
        let (_, j) = &jobs[0];
        assert!(started_from(j, false, None) && started_from(j, true, Some("w1:p2")));
        assert!(!started_from(j, true, Some("w1:p3")) && !started_from(j, true, None));
    }

    /// A request that ran at the same time isn't a suspect once the log says it wrote
    /// nothing; one still running, or that couldn't be measured, is.
    #[test]
    fn who_wrote_nothing_is_no_suspect() {
        let log = [
            r#"{"decision":"ran","request":"1-a","session":"s","status":"ok"}"#,
            r#"{"decision":"ran","request":"2-b","session":"s","status":"ok","files":[{"path":"a.csv","change":"new"}]}"#,
            r#"{"decision":"ran","request":"3-c","session":"s","status":"ok","files_unmeasured":"slow"}"#,
            r#"{"decision":"ran","request":"4-d","status":"running","job":true}"#,
            r#"{"decision":"ran","request":"5-e","status":"running","job":true}"#,
            r#"{"decision":"ended","request":"5-e","status":"ok","job":true}"#,
        ].join("\n");
        let clean: Vec<&str> = ["1-a", "2-b", "3-c", "4-d", "5-e", "6-f"].into_iter().filter(|id| wrote_nothing(&log, id)).collect();
        assert_eq!(clean, ["1-a", "5-e"]);
    }

    /// With the structure alone, an agent hears how it went and the shape of what it left,
    /// never what it printed or a warning's words.
    #[test]
    fn the_structure_has_no_values() {
        let base = crate::testdir::Gone(std::env::temp_dir().join(format!("corral-jobs-shape-{}", std::process::id())));
        std::fs::create_dir_all(&base.0).unwrap();
        let (out, err) = (base.0.join("out.log"), base.0.join("err.log"));
        std::fs::write(&out, "patient 4711\nmean 3.2\n").unwrap();
        let job = crate::json::parse(r#"{"status":"error","exit":3,"objects":[{"name":"d","class":"data.frame","rows":10,"cols":2},{"name":"m","class":"lm"}]}"#).unwrap();
        let end = crate::json::parse(r#"{"warnings":["4711 is odd"]}"#).unwrap();
        let s = structure(&job, &end, &out, &err);
        assert!(!s.contains("4711") && !s.contains("3.2"), "{s}");
        assert!(s.contains('3') && s.contains("d (data.frame, 10 × 2); m (lm)"), "{s}");
    }
}
