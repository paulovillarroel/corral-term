//! `corral context`: what an agent needs to know before it runs anything here, in one
//! call. The consoles (running or not, their session, version and folder, which one
//! shows, whether SQL works there) and the rules the user set for agents, as they apply
//! to each session. Built from the files Corral already writes and its settings, plus
//! herdr's list of panes: it starts no console and asks nothing over the network.
//! `--json` is for agents; without it, the same in words (the palette shows it).

use crate::console;
use crate::env;
use crate::herdr;
use crate::i18n::tr;
use crate::json::{obj, Value};
use std::path::Path;

/// The panes Corral's own programs run in: the consoles, the editor and the variables.
const CORRAL_PROGRAMS: &[&str] = &["corral:r", "corral:python", "corral:script", "corral:vars"];

fn usage() -> &'static str {
    tr("usage: corral context [--json]", "uso: corral context [--json]")
}

/// `corral context [--json]`; `corral _context` is the palette's popup.
pub fn run(args: &[String], popup: bool) -> Result<(), String> {
    if env::wants_help(args) {
        println!("{}", usage());
        return Ok(());
    }
    if let Some(bad) = args.iter().find(|a| a.as_str() != "--json") {
        return Err(trf!("unknown option {bad}\n{}", "opción desconocida {bad}\n{}", usage()));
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
    let in_herdr = panes.is_ok();
    let panes = panes.unwrap_or_default();
    let showing = in_herdr.then(|| env::active_lang(ws.as_deref(), &panes));
    let cfg = env::config();
    let python_starts = cfg.get("python_console").str().is_some() || env::which("uv").is_some();
    let consoles = ["r", "python"].iter().map(|&lang| {
        let found = if in_herdr { console::session(lang, ws.as_deref()) } else { Err(String::new()) };
        let entry = match found {
            Ok((pane, s)) => {
                let dir = Path::new(s.get("dir").str().unwrap_or(""));
                let rules = crate::profile::session_rules(dir, &s);
                // What the user allowed for the rest of this session (balanced only).
                let allows = if rules.access == "balanced" { crate::profile::session_allows(dir) } else { Vec::new() };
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
    let agent_panes: Vec<Value> = panes.iter().filter(|p| !p.get("label").str().is_some_and(|l| CORRAL_PROGRAMS.contains(&l)))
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
        .collect();
    obj(vec![
        ("corral", env!("CARGO_PKG_VERSION").into()),
        ("herdr", in_herdr.into()),
        ("workspace", ws.map(Value::from).unwrap_or(Value::Null)),
        ("showing", showing.map(Value::from).unwrap_or(Value::Null)),
        ("consoles", obj(consoles)),
        ("agents", obj(vec![("access", here.access.into()), ("output", here.output.into()), ("profile", here.profile.into()),
                            ("panes", Value::Arr(agent_panes))])),
    ])
}

pub(crate) fn access_words(access: &str) -> &'static str {
    match access {
        "on" => tr("run code without asking", "ejecutan código sin preguntar"),
        "balanced" => tr("run code without asking, except requests that delete files or change or move one that was there before the session, run system commands, reach the network, install or remove packages, read credentials, send data out by the clipboard or email, run code built from text or a script Corral can't read, end the session or clear all its objects, or run SQL that changes or deletes existing data, writes a file, attaches a database or installs or loads an extension: those wait for the user's approval, found by the names of the calls in the code (one Corral doesn't know runs without asking)",
                         "ejecutan código sin preguntar, salvo peticiones que borran archivos o cambian o mueven uno que ya estaba antes de la sesión, ejecutan comandos del sistema, se conectan a la red, instalan o quitan paquetes, leen credenciales, sacan datos por el portapapeles o el correo, ejecutan código armado desde texto o un script que Corral no puede leer, terminan la sesión o borran todos sus objetos, o ejecutan SQL que cambia o borra datos existentes, escribe un archivo, adjunta una base de datos o instala o carga una extensión: esas esperan la aprobación del usuario, y se detectan por el nombre de las llamadas en el código (una que Corral no conoce se ejecuta sin preguntar)"),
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
                parts.push(trf!("allowed this session: {}", "permitido en esta sesión: {}", crate::profile::allows_words(&allows)));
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
    for p in a.get("panes").arr() {
        let (mark, line) = pane_words(p);
        out += &format!("  {mark:<8} {line}\n");
    }
    out
}

/// An agent pane's line: how the agent treats its own shell commands, marked `!` when
/// nothing checks them and `?` when Corral can't tell.
fn pane_words(p: &Value) -> (&'static str, String) {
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
            let agent = p.get("agent").str().unwrap_or("");
            let why = if !from.is_empty() {
                trf!("it couldn't read {from}, or doesn't know what it sets", "no pudo leer {from}, o no conoce lo que fija")
            } else if env::AGENTS.iter().any(|(cmd, _)| *cmd == agent) {
                tr("it couldn't see what runs in the pane", "no pudo ver lo que corre en el panel").to_string()
            } else {
                tr("it doesn't know this agent", "no conoce este agente").to_string()
            };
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
            ]))])),
        ]);
        let text = words(&ctx);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 14, "{text}");
        let want: [(&str, &[&str]); 8] = [
            ("!", &["Claude Code", "w1:p1", "--dangerously-skip-permissions", "corral eval"]),
            ("", &["Claude Code", "w1:p2", "auto", tr("its default", "su valor por defecto")]),
            ("", &["opencode", "w1:p3", "ask", "~/.config/opencode/opencode.json"]),
            ("", &["Codex", "w1:p4", "workspace-write", "sandbox"]),
            ("?", &["opencode", "w1:p5", "~/opencode.jsonc"]),
            ("", &["Gemini CLI", "w1:p6", "plan", "~/.gemini/settings.json"]),
            ("?", &["aider", "w1:p7", tr("doesn't know this agent", "no conoce este agente")]),
            ("?", &["Claude Code", "w1:p8", tr("couldn't see what runs", "no pudo ver lo que corre")]),
        ];
        for (line, (mark, parts)) in lines[6..].iter().zip(want) {
            assert_eq!(line.split_whitespace().next() == Some(mark), !mark.is_empty(), "{line}");
            for part in parts {
                assert!(line.contains(part), "{part} missing in: {line}");
            }
        }
    }
}
