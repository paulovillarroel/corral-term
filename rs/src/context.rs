//! `corral context`: what an agent needs to know before it runs anything here, in one
//! call. The consoles (running or not, their session, version and folder, which one
//! shows, whether SQL works there) and the rules the user set for agents, as they apply
//! to each session. Built from the files Corral already writes and its settings, plus
//! herdr's list of panes: it starts no console and asks nothing over the network.
//! `--json` is for agents; without it, the same in words (the palette shows it).
//! `--agent-start` is what an agent's start hook runs (the installer adds one to Claude
//! Code, Codex, Antigravity and Gemini CLI, and a plugin in opencode that reads the same
//! JSON): inside a herdr workspace with Corral's panes, a few lines that tell the agent so,
//! in the JSON their SessionStart hooks read (Antigravity's, `--agent-start agy`, is another);
//! elsewhere nothing.
//! The agent's own context shows it the folder, not herdr's variables, so without this
//! it can't tell that the user's live session is next to it.

use crate::console;
use crate::env;
use crate::herdr;
use crate::i18n::tr;
use crate::json::{obj, Value};
use std::io::{IsTerminal, Read};
use std::path::Path;

/// The most of a hook's input read: what Antigravity sends at a session's start is far less.
const INPUT_MOST: u64 = 1 << 20;

/// The panes Corral's own programs run in: the consoles, the editor, the variables and a
/// job's output.
const CORRAL_PROGRAMS: &[&str] = &["corral:r", "corral:python", "corral:script", "corral:vars", crate::jobs_window::LABEL];

fn usage() -> &'static str {
    tr("usage: corral context [--json | --agent-start [agy]]", "uso: corral context [--json | --agent-start [agy]]")
}

/// `corral context [--json | --agent-start [agy]]`; `corral _context` is the palette's popup.
pub fn run(args: &[String], popup: bool) -> Result<(), String> {
    if env::wants_help(args) {
        println!("{}", usage());
        return Ok(());
    }
    let start = args.iter().position(|a| a == "--agent-start");
    // Antigravity's hooks answer in JSON of their own.
    let agy = start.is_some_and(|at| args.get(at + 1).is_some_and(|a| a == "agy"));
    if let Some((_, bad)) = args.iter().enumerate()
        .find(|(i, a)| a.as_str() != "--json" && a.as_str() != "--agent-start" && !(agy && start == i.checked_sub(1))) {
        return Err(trf!("unknown option {bad}\n{}", "opción desconocida {bad}\n{}", usage()));
    }
    if start.is_some() {
        // A hook never fails the agent's start: nothing to say prints nothing.
        match if agy && !to_session_folder() { None } else { agent_start() } {
            Some(text) if agy => println!("{}", agy_output(&text)),
            Some(text) => println!("{}", hook_output(&text)),
            None => {}
        }
        return Ok(());
    }
    let json = args.iter().any(|a| a == "--json");
    // From the palette there is no terminal to print to: a popup has one.
    if !popup && !json && std::env::var_os("HERDR_PLUGIN_ID").is_some() {
        return crate::vars::open_popup("context", &[]);
    }
    let ctx = gather();
    if json {
        println!("{}", ctx.to_json());
    } else {
        print!("{}", words(&ctx));
    }
    if popup {
        println!("\n{}", tr("Press Enter to close.", "Presiona Enter para cerrar."));
        let _ = std::io::stdin().read_line(&mut String::new());
    }
    Ok(())
}

/// The snapshot, as `--json` prints it.
fn gather() -> Value {
    let ws = env::current_workspace();
    let panes = herdr::panes(ws.as_deref());
    gather_from(ws, panes, in_a_pane())
}

/// Whether this runs in a herdr pane, with its workspace from the variables herdr gives
/// its panes; elsewhere (an editor's terminal, the palette) the workspace is the one herdr
/// has in front, which isn't the caller's.
fn in_a_pane() -> bool {
    env::in_herdr() && std::env::var("HERDR_WORKSPACE_ID").is_ok_and(|w| !w.is_empty())
}

/// Whether Corral's panes are open among `panes` (a workspace's): its script, consoles,
/// variables or shell, by their labels, with or without a console running.
pub(crate) fn has_layout(panes: &[Value]) -> bool {
    panes.iter().any(|p| p.get("label").str().is_some_and(|l| l.starts_with("corral:") && l != crate::jobs_window::LABEL))
}

/// The snapshot, from the workspace and its panes (Err: not in herdr). `layout` says
/// whether Corral's panes are in the caller's own workspace: `own`, it runs in one of its panes.
fn gather_from(ws: Option<String>, panes: Result<Vec<Value>, String>, own: bool) -> Value {
    let in_herdr = panes.is_ok();
    let layout = own && panes.as_deref().is_ok_and(has_layout);
    let showing = panes.as_deref().ok().map(|p| env::active_lang(ws.as_deref(), p));
    let cfg = env::config();
    let python_starts = cfg.get("python_console").str().is_some() || env::which("uv").is_some();
    let consoles = ["r", "python"].iter().map(|&lang| {
        // From a pane, the consoles of its own workspace, as `corral eval` uses them: never
        // one in another workspace, whose objects its requests wouldn't see.
        let found = match &panes {
            Ok(list) if own => console::session_of(lang, herdr::labeled(list, &console::label(lang)).map(|p| herdr::pane_id(p).to_string())),
            Ok(_) => console::session(lang, ws.as_deref()),
            Err(_) => Err(String::new()),
        };
        let entry = match found {
            Ok((pane, s)) => {
                let dir = Path::new(s.get("dir").str().unwrap_or(""));
                let rules = crate::profile::session_rules(dir, &s);
                // What the user allowed for the rest of this session or for its project
                // (balanced only).
                let allows = if rules.access == "balanced" { crate::profile::all_allowed(dir) } else { Vec::new() };
                let (sensitive, acc, out) = (rules.sensitive, rules.access, rules.output);
                let version = s.get(if lang == "python" { "python_version" } else { "r_version" }).clone();
                obj(vec![("running", true.into()), ("pane", pane.into()), ("session", s.get("id").clone()),
                         ("version", version), ("cwd", s.get("cwd").clone()),
                         ("showing", (showing.as_deref() == Some(lang)).into()),
                         // A session from before this field was written: unknown.
                         ("sql", s.get("sql").clone()),
                         ("sensitive", sensitive.into()), ("access", acc.into()), ("output", out.into()),
                         ("profile", rules.profile.into()),
                         ("allowed", Value::Arr(allows.iter().map(|k| Value::from(k.as_str())).collect()))])
            }
            Err(why) => {
                let mut v = vec![("running", false.into())];
                if lang == "python" {
                    // The first Python request starts it (uv, or the console you set).
                    v.push(("starts_on_request", python_starts.into()));
                }
                // Why not, when it adds something: what an agent should tell the user.
                if !why.is_empty() && !(lang == "python" && python_starts) {
                    v.push(("note", why.into()));
                }
                obj(v)
            }
        };
        (lang, entry)
    }).collect::<Vec<_>>();
    // The rules for a console that starts here now (the project's profile included).
    let here = crate::profile::folder_rules(&std::env::current_dir().unwrap_or_else(|_| env::home()));
    // The agents in this workspace and how each treats its own shell commands, which these
    // rules don't cover (crate::permissions). The panes Corral's own programs run in never
    // hold an agent; its shell (corral layout --shell) can. A pane herdr sees an agent in
    // that Corral can't read (its processes out of reach, or an agent Corral doesn't know)
    // is listed as unknown, not left out: left out would read as no agent there.
    let agent_panes = agent_panes(panes.as_deref().unwrap_or(&[]));
    obj(vec![
        ("corral", env!("CARGO_PKG_VERSION").into()),
        ("herdr", in_herdr.into()),
        ("layout", layout.into()),
        ("workspace", ws.map(Value::from).unwrap_or(Value::Null)),
        ("showing", showing.map(Value::from).unwrap_or(Value::Null)),
        ("consoles", obj(consoles)),
        ("agents", obj(vec![("access", here.access.into()), ("output", here.output.into()), ("profile", here.profile.into()),
                            ("panes", Value::Arr(agent_panes))])),
    ])
}

/// What `--agent-start` tells the agent, or None: outside a herdr pane (its own
/// workspace, from the variables herdr gives its panes, so an agent elsewhere never hears
/// of the workspace herdr has in front), in a workspace without Corral's panes, or with
/// `corral config agent_hint off`. Settings it can't read stay quiet too: they may hold
/// that off.
fn agent_start() -> Option<String> {
    let cfg = env::config();
    if env::config_unreadable(&cfg) || cfg.get("agent_hint").str() == Some("off") || !in_a_pane() {
        return None;
    }
    let ws = std::env::var("HERDR_WORKSPACE_ID").ok()?;
    let panes = herdr::panes(Some(&ws)).ok()?;
    if !has_layout(&panes) {
        return None;
    }
    Some(start_text(&gather_from(Some(ws), Ok(panes), true)))
}

/// The JSON a SessionStart hook prints to add text to the agent's context: Claude Code,
/// Codex and Gemini CLI read the same shape, and so does Corral's opencode plugin.
fn hook_output(text: &str) -> String {
    obj(vec![("hookSpecificOutput", obj(vec![("hookEventName", "SessionStart".into()), ("additionalContext", text.into())]))]).to_json()
}

/// The same for Antigravity, whose SessionStart hook adds a message to the conversation. It
/// takes this shape and no other key: with one it doesn't know, it drops the whole answer.
fn agy_output(text: &str) -> String {
    let message = obj(vec![("systemMessage", obj(vec![("systemMessage", text.into())]))]);
    obj(vec![("injectSteps", Value::Arr(vec![message]))]).to_json()
}

/// Antigravity runs its hooks in the folder of their file, not in the agent's, which it
/// names in their input: from there, the rules the agent hears are its project's. False
/// when it can't go there: another folder's rules could leave out that the project is
/// sensitive. From a terminal there is no input, and this folder is the one.
fn to_session_folder() -> bool {
    if std::io::stdin().is_terminal() {
        return true;
    }
    let mut text = String::new();
    let _ = std::io::stdin().take(INPUT_MOST).read_to_string(&mut text);
    session_folder(&text).is_some_and(|dir| std::env::set_current_dir(dir).is_ok())
}

/// The agent's folder in the input of one of Antigravity's hooks.
fn session_folder(input: &str) -> Option<std::path::PathBuf> {
    let cwd = crate::json::parse(input).ok()?.get("cwd").str().map(std::path::PathBuf::from)?;
    cwd.is_absolute().then_some(cwd)
}

/// What the agent hears about its task list, each agent's own, which it shows in its pane.
/// Without it Claude Code's newer models don't keep one, even with the tool at hand (none
/// in seven runs of the same work, against four in four with it). A change sent with the
/// next call costs no turn of the model's; the last sentence keeps questions without a list.
const TASKS: &str = "Keep work of several steps in a task list (your tool for it), so the user sees what is done, under way and left: \
    planned first, in their language, each change sent with the next call; none for a question.";

/// The lines for the agent, from the snapshot: where the user's session is, to run R,
/// Python and SQL there with `corral eval` (the skill says how), what stays as usual and
/// the rules. For the agent, so in English, as Corral's skill is. No folders: they arrive
/// without the agent asking, and `corral context --json` has them.
fn start_text(ctx: &Value) -> String {
    let langs = [("r", "R"), ("python", "Python")];
    let up = |lang: &str| ctx.get("consoles").get(lang).get("running") == &Value::Bool(true);
    let running: Vec<String> = langs.iter().filter(|(lang, _)| up(lang)).map(|&(lang, name)| {
        match ctx.get("consoles").get(lang).get("version").str().filter(|v| !v.is_empty()) {
            Some(v) => format!("{name} console ({name} {v})"),
            None => format!("{name} console"),
        }
    }).collect();
    let python_waits = ctx.get("consoles").get("python").get("starts_on_request") == &Value::Bool(true);
    let session = match running.as_slice() {
        [] => "its panes are open, with no console running yet; `corral eval` starts one".to_string(),
        [one] if python_waits => format!("the user's {one} is running; Python's starts with the first `corral eval --lang python`"),
        [one] => format!("the user's {one} is running"),
        both => format!("the user's {} are running", both.join(" and ")),
    };
    // The rules of the consoles running, each its own when they differ; with none
    // running, those of one that would start here.
    let profile = |v: &Value| v.get("profile").str().unwrap_or("balanced").to_string();
    let named: Vec<(&str, String)> = langs.iter().filter(|(lang, _)| up(lang))
        .map(|&(lang, name)| (name, profile(ctx.get("consoles").get(lang)))).collect();
    let rules = match named.as_slice() {
        [] => format!("Your requests here follow the {} profile", profile(ctx.get("agents"))),
        [(_, p), rest @ ..] if rest.iter().all(|(_, q)| q == p) => format!("Your requests here follow the {p} profile"),
        each => format!("Your requests follow each console's own profile ({})",
                        each.iter().map(|(name, p)| format!("{name}: {p}")).collect::<Vec<_>>().join(", ")),
    };
    let data = sensitive_start(ctx);
    format!("Corral is open in this herdr workspace: {session}. The user sees what runs there. \
             Run code in it with `corral eval --lang r|python|sql`, following the corral skill (load it before the first request), \
             not with Rscript, python or an R of your own: each request then shows in the user's console, its objects and plots \
             stay in their session, and Corral's audit log keeps it for them to review. \
             The project's scripts, and what takes minutes, run apart with `corral run scripts/build.R`, not Rscript. \
             {TASKS} \
             {rules}{data}; `corral context --json` has the details.")
}

/// For a sensitive session, what the agent hears at its start besides: the profile keeps
/// values from it in corral eval, and its own tools would bring them.
fn sensitive_start(ctx: &Value) -> &'static str {
    if sensitive_here(ctx) {
        ". It is sensitive: you get only the structure of results, so don't open the project's data files with your own shell or file tools \
         (`cat`, `head`, reading the file, `Rscript`, `python`), which would bring you their values; get what you need through `corral eval`"
    } else {
        ""
    }
}

pub(crate) fn access_words(access: &str) -> &'static str {
    match access {
        "on" => tr("run code without asking", "ejecutan código sin preguntar"),
        "balanced" => tr("run code without asking, except requests that delete files or change or move one that was there before the session, run system commands, reach the network, install or remove packages, read credentials, send data out by the clipboard or email, run code built from text or a script Corral can't read, end the session or clear all its objects, or run SQL that changes or deletes existing data, writes a file, attaches a database or installs or loads an extension: those wait for the user's approval, found by the names of the calls in the code and, for an overwrite, by the path written in it (a call Corral doesn't know, or an overwrite whose path is in a variable, runs without asking)",
                         "ejecutan código sin preguntar, salvo peticiones que borran archivos o cambian o mueven uno que ya estaba antes de la sesión, ejecutan comandos del sistema, se conectan a la red, instalan o quitan paquetes, leen credenciales, sacan datos por el portapapeles o el correo, ejecutan código armado desde texto o un script que Corral no puede leer, terminan la sesión o borran todos sus objetos, o ejecutan SQL que cambia o borra datos existentes, escribe un archivo, adjunta una base de datos o instala o carga una extensión: esas esperan la aprobación del usuario, y se detectan por el nombre de las llamadas en el código y, en una sobrescritura, por la ruta escrita en ella (una llamada que Corral no conoce, o una sobrescritura cuya ruta está en una variable, se ejecuta sin preguntar)"),
        "off" => tr("can't run code", "no pueden ejecutar código"),
        _ => tr("ask before each request", "preguntan antes de cada petición"),
    }
}

fn output_words(output: &str) -> &'static str {
    match output {
        "review" => tr("you review results before they see them", "revisas los resultados antes de que los vean"),
        "structure" => tr("see only the structure of results", "ven solo la estructura de los resultados"),
        _ => tr("see full results", "ven los resultados completos"),
    }
}

/// The same snapshot in words, for people.
fn words(ctx: &Value) -> String {
    let mut out = String::new();
    out += tr("What your agent sees (corral context; --json gives it to agents)\n\n",
              "Lo que ve tu agente (corral context; --json se lo da a los agentes)\n\n");
    if ctx.get("herdr") != &Value::Bool(true) {
        out += tr("Not in herdr: there are no Corral consoles here.\n", "Fuera de herdr: aquí no hay consolas de Corral.\n");
    }
    let home = env::home().to_string_lossy().to_string();
    for (lang, name) in [("r", "R"), ("python", "Python")] {
        let c = ctx.get("consoles").get(lang);
        let line = if c.get("running") == &Value::Bool(true) {
            let mut parts = vec![
                tr("running", "corriendo").to_string(),
                c.get("pane").str().unwrap_or("").to_string(),
                format!("{name} {}", c.get("version").str().unwrap_or("")),
                c.get("cwd").str().unwrap_or("").replace(&home, "~"),
            ];
            if c.get("showing") == &Value::Bool(true) {
                parts.push(tr("in view", "a la vista").into());
            }
            parts.push(match c.get("sql") {
                Value::Bool(true) => tr("SQL: yes", "SQL: sí").into(),
                Value::Bool(false) => tr("SQL: no (needs duckdb)", "SQL: no (falta duckdb)").into(),
                _ => tr("SQL: unknown", "SQL: no se sabe").into(),
            });
            let allows: Vec<String> = c.get("allowed").arr().iter().filter_map(|k| k.str().map(String::from)).collect();
            if !allows.is_empty() {
                parts.push(trf!("allowed without asking: {}", "permitido sin preguntar: {}", crate::profile::allows_words(&allows)));
            }
            if c.get("sensitive") == &Value::Bool(true) {
                parts.push(trf!("sensitive: agents {}, {}", "sensible: los agentes {}, {}",
                                access_words(c.get("access").str().unwrap_or("ask")),
                                output_words(c.get("output").str().unwrap_or("structure"))));
            }
            parts.retain(|p| !p.is_empty());
            parts.join(" · ")
        } else if c.get("starts_on_request") == &Value::Bool(true) {
            tr("not running · starts with the first Python request", "no está corriendo · arranca con la primera petición de Python").into()
        } else {
            c.get("note").str().map(String::from).unwrap_or_else(|| tr("not running", "no está corriendo").into())
        };
        out += &format!("  {name:<8} {line}\n");
    }
    let a = ctx.get("agents");
    out += &format!("  {:<8} {} · {}\n", tr("Agents", "Agentes"),
                    access_words(a.get("access").str().unwrap_or("ask")), output_words(a.get("output").str().unwrap_or("full")));
    // Where these rules end, always: silence about an agent's shell would read as covered.
    out += &format!("  {:<8} {}\n", "Shell", tr("these rules cover what an agent sends with corral eval; what it runs in its own shell is up to its own permissions, as it started (a change made while it runs doesn't show here)",
                                                "estas reglas cubren lo que un agente manda con corral eval; lo que ejecuta en su propia shell lo deciden sus permisos, tal como arrancó (un cambio hecho mientras corre no se ve aquí)"));
    let sensitive = sensitive_here(ctx);
    for p in a.get("panes").arr() {
        let (mark, line) = pane_words(p, sensitive);
        out += &format!("  {mark:<8} {line}\n");
    }
    out
}

/// The panes among `panes` (a workspace's) that run an agent, and how each treats its own
/// shell commands, as `agents.panes` in `corral context --json`.
pub(crate) fn agent_panes(panes: &[Value]) -> Vec<Value> {
    panes.iter().filter(|p| !p.get("label").str().is_some_and(|l| CORRAL_PROGRAMS.contains(&l)))
        .filter_map(|p| {
            let pane = herdr::pane_id(p);
            let entry = |agent: &str, shell: &str, mode: String, from: String| obj(vec![
                ("pane", pane.into()), ("agent", agent.into()), ("shell", shell.into()), ("mode", mode.into()), ("from", from.into()),
            ]);
            match herdr::agent_permissions(pane) {
                Some(a) => Some(entry(a.agent, a.shell.name(), a.mode, a.from)),
                None => p.get("agent").str().map(|seen| entry(seen, "unknown", String::new(), String::new())),
            }
        })
        .collect()
}

/// Whether the sensitive profile is in effect where the agents work: in a console running
/// here, or for a console that would start here now.
fn sensitive_here(ctx: &Value) -> bool {
    let sensitive = |v: &Value| v.get("profile").str() == Some("sensitive");
    ["r", "python"].iter().any(|lang| {
        let c = ctx.get("consoles").get(lang);
        c.get("running") == &Value::Bool(true) && sensitive(c)
    }) || sensitive(ctx.get("agents"))
}

/// An agent pane's line: how the agent treats its own shell commands, marked `!` when
/// nothing checks them, or, with the sensitive profile in effect (`sensitive`), when they
/// run without asking you at all; `?` when Corral can't tell.
fn pane_words(p: &Value, sensitive: bool) -> (&'static str, String) {
    let (mark, line) = shell_words(p);
    let agent = p.get("agent").str().unwrap_or("");
    let shell = crate::permissions::Shell::from_name(p.get("shell").str().unwrap_or(""));
    match crate::permissions::sensitive_gap(agent, shell).filter(|_| sensitive) {
        Some(gap) => ("!", format!("{line}; {gap}")),
        None => (mark, line),
    }
}

/// An agent pane's line, whatever the profile.
fn shell_words(p: &Value) -> (&'static str, String) {
    let name = env::agent_name(p.get("agent").str().unwrap_or(""));
    let pane = p.get("pane").str().unwrap_or("");
    let mode = p.get("mode").str().unwrap_or("");
    let from = p.get("from").str().unwrap_or("");
    let shown = crate::permissions::from_words(from);
    match p.get("shell").str() {
        Some("skips") => ("!", trf!("{name} in {pane} doesn't ask permission ({shown}): it runs its shell commands without asking anyone; only corral eval keeps to these rules",
                                    "{name} en {pane} no pide permiso ({shown}): ejecuta sus comandos de shell sin preguntarle a nadie; solo corral eval sigue estas reglas")),
        Some("reviews") => {
            let by = crate::permissions::reviewer_words(p.get("agent").str().unwrap_or(""), mode);
            ("", trf!("{name} in {pane} runs its shell commands without asking you; {by} ({mode} mode, {shown})",
                      "{name} en {pane} ejecuta sus comandos de shell sin preguntarte; {by} (modo {mode}, {shown})"))
        }
        Some("asks") => ("", trf!("{name} in {pane} asks you before its shell commands ({mode}, {shown})",
                                  "{name} en {pane} te pregunta antes de sus comandos de shell ({mode}, {shown})")),
        _ => {
            let why = crate::permissions::why_unknown(p.get("agent").str().unwrap_or(""), mode, from);
            ("?", trf!("{name} in {pane}: Corral can't tell whether it asks before its shell commands; {why}",
                       "{name} en {pane}: Corral no sabe si pregunta antes de sus comandos de shell; {why}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sensitive_session_asks_and_gives_only_structure() {
        use crate::eval::policy;
        assert_eq!(policy("on", None, false), ("on", "full"));
        assert_eq!(policy("on", None, true), ("ask", "structure"));
        assert_eq!(policy("off", None, true), ("off", "structure"));
        assert_eq!(policy("ask", Some("review"), true), ("ask", "review"));
        assert_eq!(policy("ask", Some("structure"), false), ("ask", "structure"));
    }

    #[test]
    fn the_words_say_what_the_json_says() {
        let ctx = obj(vec![
            ("herdr", true.into()),
            ("consoles", obj(vec![
                ("r", obj(vec![("running", true.into()), ("pane", "w1:p3".into()), ("version", "4.6.1".into()),
                               ("cwd", "/proj".into()), ("showing", true.into()), ("sql", false.into()),
                               ("sensitive", true.into()), ("access", "ask".into()), ("output", "structure".into())])),
                ("python", obj(vec![("running", false.into()), ("starts_on_request", true.into())])),
            ])),
            ("agents", obj(vec![("access", "on".into()), ("output", "full".into())])),
        ]);
        let text = words(&ctx);
        for part in ["w1:p3", "R 4.6.1", "/proj", "SQL", "duckdb", "Python"] {
            assert!(text.contains(part), "{part} missing in:\n{text}");
        }
        // Where the rules end is said with no agent pane to name too.
        let last = text.lines().last().unwrap_or("");
        assert!(last.contains("corral eval") && last.contains("Shell"), "{text}");
        assert_eq!(text.lines().count(), 6, "{text}");
    }

    /// With the sensitive profile in effect, a shell that runs without asking you gets a
    /// `!` and what closes it, auto mode included; elsewhere auto mode stays unmarked.
    #[test]
    fn a_sensitive_project_marks_a_shell_that_doesnt_ask_you() {
        let p = |en: &str, es: &str| if crate::i18n::es() { es.to_string() } else { en.to_string() };
        let pane = |shell: &str, mode: &str| obj(vec![("pane", "w1:p2".into()), ("agent", "claude".into()), ("shell", shell.into()),
                                                       ("mode", mode.into()), ("from", "default".into())]);
        let closes = p("\"defaultMode\": \"default\"", "\"defaultMode\": \"default\"");
        let (mark, line) = pane_words(&pane("reviews", "auto"), false);
        assert!(mark.is_empty() && !line.contains(&closes), "{line}");
        let (mark, line) = pane_words(&pane("reviews", "auto"), true);
        assert!(mark == "!" && line.contains(&closes) && line.contains(&p("sensitive project", "proyecto sensible")), "{line}");
        assert_eq!(pane_words(&pane("skips", "bypassPermissions"), true).0, "!");
        assert_eq!(pane_words(&pane("asks", "default"), true), pane_words(&pane("asks", "default"), false), "asking leaves nothing to add");
        assert_eq!(pane_words(&pane("unknown", ""), true).0, "?");
        // In effect where agents work: a console running here, or one that would start here.
        let ctx = |r: &str, here: &str| obj(vec![
            ("consoles", obj(vec![("r", console(!r.is_empty(), r)), ("python", console(false, ""))])),
            ("agents", obj(vec![("profile", here.into())])),
        ]);
        assert!(sensitive_here(&ctx("sensitive", "balanced")));
        assert!(sensitive_here(&ctx("", "sensitive")));
        assert!(!sensitive_here(&ctx("balanced", "balanced")));
    }

    fn console(running: bool, profile: &str) -> Value {
        if running {
            obj(vec![("running", true.into()), ("version", "4.6.1".into()), ("cwd", "/data/clinic".into()), ("profile", profile.into())])
        } else {
            obj(vec![("running", false.into())])
        }
    }

    #[test]
    fn corral_panes_are_found_by_their_labels() {
        let pane = |label: Option<&str>| match label {
            Some(l) => obj(vec![("pane_id", "w1:p1".into()), ("label", l.into())]),
            None => obj(vec![("pane_id", "w1:p1".into())]),
        };
        assert!(has_layout(&[pane(None), pane(Some("corral:vars"))]));
        assert!(has_layout(&[pane(Some("corral:script"))]), "an editor with no console running yet is Corral's too");
        assert!(!has_layout(&[pane(Some("corral:job"))]), "a job's output opens where there is no layout too");
        assert!(!has_layout(&[pane(None), pane(Some("server"))]));
        assert!(!has_layout(&[]));
        let ctx = gather_from(Some("w1".into()), Ok(vec![pane(Some("corral:r"))]), true);
        assert_eq!(ctx.get("layout"), &Value::Bool(true));
        // From outside a pane, herdr's workspace in front isn't the caller's.
        let elsewhere = gather_from(Some("w1".into()), Ok(vec![pane(Some("corral:r"))]), false);
        assert_eq!((elsewhere.get("herdr"), elsewhere.get("layout")), (&Value::Bool(true), &Value::Bool(false)));
        let outside = gather_from(None, Err("not in herdr".into()), false);
        assert_eq!((outside.get("herdr"), outside.get("layout")), (&Value::Bool(false), &Value::Bool(false)));
    }

    #[test]
    fn the_agent_is_told_where_the_session_is_and_to_use_corral_eval() {
        let ctx = |r: Value, py: Value| obj(vec![
            ("consoles", obj(vec![("r", r), ("python", py)])),
            ("agents", obj(vec![("profile", "standard".into())])),
        ]);
        let waits = obj(vec![("running", false.into()), ("starts_on_request", true.into())]);
        let text = start_text(&ctx(console(true, "sensitive"), waits.clone()));
        for part in ["R console (R 4.6.1)", "corral eval", "corral skill", "Rscript", "audit log",
                     "corral run", "task list", "sensitive profile", "corral eval --lang python", "corral context --json"] {
            assert!(text.contains(part), "{part} missing in:\n{text}");
        }
        assert!(!text.contains('\n'), "one paragraph: {text}");
        assert!(text.chars().count() < 1150, "short, it goes in every session: {} characters", text.chars().count());
        // No console yet: corral eval starts one, and the rules are those of one starting here.
        let none = start_text(&ctx(console(false, ""), waits));
        assert!(none.contains("no console running yet") && none.contains("standard profile"), "{none}");
        // Both running: both named, without the line about starting Python.
        let mut py = console(true, "balanced");
        py.set("version", "3.12.1".into());
        let both = start_text(&ctx(console(true, "balanced"), py));
        assert!(both.contains("R console (R 4.6.1") && both.contains("Python console (Python 3.12.1") && !both.contains("--lang python"), "{both}");
        assert!(both.contains("follow the balanced profile") && !text.contains("/data/clinic"), "{both}\n{text}");
        // Each console with its own profile: both named, so neither is taken for the other.
        let mut strict = console(true, "sensitive");
        strict.set("version", "3.12.1".into());
        let mixed = start_text(&ctx(console(true, "balanced"), strict));
        assert!(mixed.contains("each console's own profile (R: balanced, Python: sensitive)"), "{mixed}");
        // Sensitive: not its data files with the agent's own tools.
        let data = "don't open the project's data files";
        assert!(text.contains(data) && mixed.contains(data) && !both.contains(data), "{text}\n{mixed}\n{both}");
    }

    /// From a pane, only its own workspace's consoles count: with Corral's panes there and
    /// no console yet, a console in another workspace (this machine may have one) isn't named.
    #[test]
    fn a_pane_hears_only_of_its_own_workspace_consoles() {
        let script = obj(vec![("pane_id", "wtest:p1".into()), ("label", "corral:script".into())]);
        let ctx = gather_from(Some("w-not-a-workspace".into()), Ok(vec![script]), true);
        assert_eq!(ctx.get("layout"), &Value::Bool(true));
        for lang in ["r", "python"] {
            assert_eq!(ctx.get("consoles").get(lang).get("running"), &Value::Bool(false), "{lang}: {}", ctx.to_json());
        }
    }

    /// Antigravity takes one shape and drops an answer with any other key.
    #[test]
    fn the_hook_prints_what_antigravity_reads() {
        assert_eq!(agy_output("Corral is \"open\""), r#"{"injectSteps":[{"systemMessage":{"systemMessage":"Corral is \"open\""}}]}"#);
        // The agent's folder, from the hook's input: the hook runs in the folder of its file.
        let input = r#"{"conversationId":"x","workspacePaths":["/home/u/proj"],"hookEventName":"SessionStart","cwd":"/home/u/proj"}"#;
        assert_eq!(session_folder(input), Some("/home/u/proj".into()));
        for none in ["", "not json", "{}", r#"{"cwd":""}"#, r#"{"cwd":"proj"}"#] {
            assert_eq!(session_folder(none), None, "{none}");
        }
    }

    #[test]
    fn the_hook_prints_what_claude_codex_and_gemini_read() {
        let out = crate::json::parse(&hook_output("Corral is open")).unwrap();
        assert_eq!(out.get("hookSpecificOutput").get("hookEventName").str(), Some("SessionStart"));
        assert_eq!(out.get("hookSpecificOutput").get("additionalContext").str(), Some("Corral is open"));
    }

    /// Each agent pane gets a line, after where the rules end: how its agent treats its
    /// own shell commands, what set that, and a mark when nothing checks them or Corral
    /// can't tell.
    #[test]
    fn each_agent_pane_says_how_its_shell_runs() {
        let pane = |id: &str, agent: &str, shell: &str, mode: &str, from: &str| obj(vec![
            ("pane", id.into()), ("agent", agent.into()), ("shell", shell.into()), ("mode", mode.into()), ("from", from.into()),
        ]);
        let ctx = obj(vec![
            ("herdr", true.into()),
            ("consoles", obj(vec![("r", obj(vec![("running", false.into())])), ("python", obj(vec![("running", false.into())]))])),
            ("agents", obj(vec![("access", "balanced".into()), ("output", "full".into()), ("panes", Value::Arr(vec![
                pane("w1:p1", "claude", "skips", "bypassPermissions", "--dangerously-skip-permissions"),
                pane("w1:p2", "claude", "reviews", "auto", "default"),
                pane("w1:p3", "opencode", "asks", "ask", "~/.config/opencode/opencode.json"),
                pane("w1:p4", "codex", "reviews", "workspace-write", "default"),
                pane("w1:p5", "opencode", "unknown", "", "~/opencode.jsonc"),
                pane("w1:p6", "gemini", "asks", "plan", "~/.gemini/settings.json"),
                pane("w1:p7", "aider", "unknown", "", ""),
                pane("w1:p8", "claude", "unknown", "", ""),
                pane("w1:p9", "opencode", "unknown", "plan", "--agent plan"),
            ]))])),
        ]);
        let text = words(&ctx);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 15, "{text}");
        let want: [(&str, &[&str]); 9] = [
            ("!", &["Claude Code", "w1:p1", "--dangerously-skip-permissions", "corral eval"]),
            ("", &["Claude Code", "w1:p2", "auto", tr("its default", "su valor por defecto")]),
            ("", &["opencode", "w1:p3", "ask", "~/.config/opencode/opencode.json"]),
            ("", &["Codex", "w1:p4", "workspace-write", "sandbox"]),
            ("?", &["opencode", "w1:p5", "~/opencode.jsonc"]),
            ("", &["Gemini CLI", "w1:p6", "plan", "~/.gemini/settings.json"]),
            ("?", &["aider", "w1:p7", tr("doesn't know this agent", "no conoce este agente")]),
            ("?", &["Claude Code", "w1:p8", tr("couldn't see what runs", "no pudo ver lo que corre")]),
            ("?", &["opencode", "w1:p9", "build", "plan (--agent plan)"]),
        ];
        for (line, (mark, parts)) in lines[6..].iter().zip(want) {
            assert_eq!(line.split_whitespace().next() == Some(mark), !mark.is_empty(), "{line}");
            for part in parts {
                assert!(line.contains(part), "{part} missing in: {line}");
            }
        }
    }
}
