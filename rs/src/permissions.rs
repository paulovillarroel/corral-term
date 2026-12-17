//! How an agent Corral knows treats the commands it runs in its own shell. Corral's
//! rules cover what an agent sends with `corral eval`; what it runs in its own shell goes
//! through the agent's own permissions. This module reads those from outside, to tell you
//! (the agent pane's border, `corral context`, `corral doctor`): it never changes them.
//!
//! Three states, and one for not knowing: the agent asks you before each shell command
//! (`asks`); runs them without asking you, past a reviewer or sandbox of its own
//! (`reviews`: Claude Code's auto mode, where a classifier checks each one, or Codex's
//! sandbox); or runs them with nothing in between (`skips`:
//! `--dangerously-skip-permissions`, `--yolo`, opencode's default).
//!
//! Each agent is read in full: the command line, its settings files in the order it reads
//! them, and its built-in default (auto mode in Claude Code 2.1.283 and later and in
//! Antigravity 1.5.7 and later, a sandbox in Codex, asking in Gemini CLI, allow in
//! opencode). What doesn't show from outside: a mode changed while the agent runs (Claude
//! Code's and Antigravity's Shift+Tab, Codex's /permissions, Gemini CLI's Ctrl+Y,
//! opencode's settings), and settings an organization serves from a server
//! or through macOS's device management. A Claude Code older than 2.1.283 may still start
//! by asking; it reads as auto, the way Corral errs here: toward fewer checks than there
//! are, never more.

use crate::env::AGENTS;
use crate::i18n::tr;
use crate::json::{self, Value};
use std::path::{Path, PathBuf};

/// What an agent does with the commands it runs in its own shell.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shell {
    /// It asks you before each one.
    Asks,
    /// It runs them without asking you, past a reviewer of its own.
    Reviews,
    /// It runs them with nothing in between.
    Skips,
    /// Corral can't tell from outside.
    Unknown,
}

impl Shell {
    /// Its name in `corral context --json`.
    pub fn name(self) -> &'static str {
        match self {
            Shell::Asks => "asks",
            Shell::Reviews => "reviews",
            Shell::Skips => "skips",
            Shell::Unknown => "unknown",
        }
    }

    /// The state `corral context --json` names (name); unknown for any other.
    pub fn from_name(name: &str) -> Shell {
        match name {
            "asks" => Shell::Asks,
            "reviews" => Shell::Reviews,
            "skips" => Shell::Skips,
            _ => Shell::Unknown,
        }
    }
}

/// An agent's permissions for its shell commands, and what set them.
#[derive(Clone, Debug, PartialEq)]
pub struct Permissions {
    /// The agent's command, as in AGENTS.
    pub agent: &'static str,
    pub shell: Shell,
    /// The mode as the agent names it in its flags or settings (`auto`,
    /// `bypassPermissions`, `allow`…), or empty when Corral can't tell.
    pub mode: String,
    /// What set it: the flags as written, a settings file (~ for the home folder), an
    /// environment variable, or `default`, the agent's own. Empty for an agent Corral only
    /// reads the flags of.
    pub from: String,
}

impl Permissions {
    fn new(agent: &'static str, shell: Shell, mode: &str, from: impl Into<String>) -> Self {
        Permissions { agent, shell, mode: mode.to_string(), from: from.into() }
    }

    /// What the agent pane's border says after the agent's name: only when it runs its
    /// shell commands without asking you.
    pub fn border_word(&self) -> Option<String> {
        match self.shell {
            Shell::Skips => Some(tr("doesn't ask permission", "no pide permiso").to_string()),
            Shell::Reviews => Some(trf!("{} mode", "modo {}", self.mode)),
            Shell::Asks | Shell::Unknown => None,
        }
    }

    /// Where it comes from, for people (from_words).
    pub fn where_from(&self) -> String {
        from_words(&self.from)
    }
}

/// Why Corral can't tell how an agent runs its shell commands, from what it found: the
/// agent, the mode and where it came from, as in Permissions.
pub fn why_unknown(agent: &str, mode: &str, from: &str) -> String {
    if agent == "opencode" && !mode.is_empty() {
        trf!("it reads only opencode's build agent, and this one starts {mode} ({from})",
             "solo lee el agente build de opencode, y este arranca {mode} ({from})")
    } else if agent == "agy" && !mode.is_empty() {
        trf!("it goes on with a conversation, and {from} lets every command run ({mode}) if that is the conversation's project",
             "sigue una conversación, y {from} deja correr todo comando ({mode}) si ese es el proyecto de la conversación")
    } else if !from.is_empty() {
        trf!("it couldn't read {from}, or doesn't know what it sets", "no pudo leer {from}, o no conoce lo que fija")
    } else if AGENTS.iter().any(|(cmd, _)| *cmd == agent) {
        tr("it couldn't see what runs in the pane", "no pudo ver lo que corre en el panel").to_string()
    } else {
        tr("it doesn't know this agent", "no conoce este agente").to_string()
    }
}

/// What stands between an agent and the shell commands it runs without asking you
/// (Shell::Reviews), by its mode, for people: Claude Code's classifier, Codex's sandbox,
/// Codex's sandbox with its reviewer answering in your place, or Antigravity's sandbox,
/// with its check of what leaves it in auto mode.
pub fn reviewer_words(agent: &str, mode: &str) -> &'static str {
    match (agent, mode) {
        ("codex", "auto_review") => tr("they run inside a sandbox of its own, and when one needs to leave it, a reviewer of its own approves it instead of asking you",
                                       "corren dentro de un sandbox propio, y si uno necesita salir de él, lo aprueba un revisor propio en vez de preguntarte"),
        ("agy", "auto") => tr("they run inside a sandbox of its own, and when one needs to leave it, a check of its own decides whether to ask you",
                              "corren dentro de un sandbox propio, y si uno necesita salir de él, una comprobación propia decide si te pregunta"),
        ("codex" | "agy", _) => tr("they run inside a sandbox of its own", "corren dentro de un sandbox propio"),
        _ => tr("a classifier of its own reviews them", "los revisa un clasificador propio"),
    }
}

/// In a sensitive project, what the agent's own shell leaves open (Corral's `!`, or `✗`
/// when nothing checks it), said after the line that it runs its shell commands without
/// asking you: any of those commands can read the data whose values the profile keeps from
/// it, around `corral eval`. None when it asks, or when Corral can't tell. Auto mode is no
/// alarm elsewhere; here the profile's own setup asks for asking.
pub fn sensitive_gap(agent: &str, shell: Shell) -> Option<String> {
    match shell {
        Shell::Reviews | Shell::Skips => Some(trf!(
            "in a sensitive project, any of them can read the data whose values Corral keeps from it; to have it ask: {}",
            "en un proyecto sensible, cualquiera de ellos puede leer los datos cuyos valores Corral le oculta; para que pregunte: {}",
            to_ask(agent))),
        Shell::Asks | Shell::Unknown => None,
    }
}

/// The setting that makes an agent ask before each shell command, as the security model's
/// setup for sensitive data gives it, and what would still override it: the line it
/// follows says what sets the mode now.
pub fn to_ask(agent: &str) -> &'static str {
    match agent {
        "claude" => tr("\"defaultMode\": \"default\" in the project's .claude/settings.json, with no --permission-mode, --dangerously-skip-permissions or allow rule for every Bash command overriding it",
                       "\"defaultMode\": \"default\" en .claude/settings.json del proyecto, sin --permission-mode, --dangerously-skip-permissions ni una regla allow para todo comando Bash que lo anule"),
        "codex" => tr("trust_level = \"untrusted\" for the project in ~/.codex/config.toml, with no approval policy (-a, approval_policy) or --sandbox danger-full-access overriding it",
                      "trust_level = \"untrusted\" para el proyecto en ~/.codex/config.toml, sin una política de aprobación (-a, approval_policy) ni --sandbox danger-full-access que lo anule"),
        "agy" => tr("\"toolPermission\": \"strict\" in ~/.gemini/antigravity-cli/settings.json, with no --dangerously-skip-permissions, --settings or allow rule for every command (command(*), see /permissions) overriding it",
                    "\"toolPermission\": \"strict\" en ~/.gemini/antigravity-cli/settings.json, sin --dangerously-skip-permissions, --settings ni una regla allow para todo comando (command(*), míralas en /permissions) que lo anule"),
        "gemini" => tr("its default approval mode, with no --yolo, and no shell in --allowed-tools, tools.allowed, tools.core or a policy that allows every command",
                       "su modo de aprobación por defecto, sin --yolo, y sin la shell en --allowed-tools, tools.allowed, tools.core ni una política que permita todo comando"),
        "opencode" => tr("\"permission\": {\"bash\": \"ask\"} in the project's opencode.json, under agent.build when a rule for the build agent allows it, with no \"autoaccept\" in cli.json's session.permissions",
                         "\"permission\": {\"bash\": \"ask\"} en opencode.json del proyecto, bajo agent.build cuando una regla del agente build lo permite, sin \"autoaccept\" en session.permissions de cli.json"),
        _ => tr("its permissions set to ask before each shell command", "sus permisos para que pregunte antes de cada comando de shell"),
    }
}

/// Where a mode comes from, for people: the agent's default in words, the rest as written.
pub fn from_words(from: &str) -> String {
    if from == "default" { tr("its default", "su valor por defecto").to_string() } else { from.to_string() }
}

/// A settings file's name for people, or the flag as written, and what it says.
type Layer = (String, Value);

/// Where an agent's settings are found: the home folder, the folder the agent runs in, its
/// environment (NAME=value, as the system gives a process's), and the system's root (`/`),
/// under which an organization's managed settings are.
pub struct Place<'a> {
    pub home: &'a Path,
    pub cwd: Option<&'a Path>,
    pub env: &'a [String],
    pub root: &'a Path,
}

impl Place<'_> {
    fn var(&self, name: &str) -> Option<&str> {
        self.env.iter().rev().find_map(|kv| kv.strip_prefix(name)?.strip_prefix('=')).filter(|v| !v.is_empty())
    }

    /// A file's name for people, under ~ when it is in the home folder, and its text (Text).
    fn read(&self, path: &Path) -> (String, Text) {
        let shown = match path.strip_prefix(self.home) {
            Ok(rest) => format!("~/{}", rest.display()),
            Err(_) => path.display().to_string(),
        };
        (shown, text(path))
    }
}

/// A settings file: its text; None when it isn't there, or Corral may not open it, as for
/// the agent; Err when it is there but isn't a file Corral reads whole (a device, a pipe,
/// a folder, over a megabyte, not text), so Corral can't tell what it says.
type Text = Result<Option<String>, ()>;

/// The largest settings file Corral reads.
const LARGEST: u64 = 1 << 20;

/// A settings file, read only when it is a regular file of at most LARGEST bytes, what
/// it links to included: a project's settings can be a link (git keeps them) to a device
/// or a pipe, which would never end or never answer, and Corral reads them each time you
/// ask for the context, run doctor or the agent's border is refreshed.
fn text(path: &Path) -> Text {
    use std::io::Read;
    let Ok(meta) = std::fs::metadata(path) else { return Ok(None) };
    if !meta.is_file() || meta.len() > LARGEST {
        return Err(());
    }
    let Ok(f) = std::fs::File::open(path) else { return Ok(None) };
    // At most one byte past the limit, also if the file grew since its size was read.
    let mut text = String::new();
    f.take(LARGEST + 1).read_to_string(&mut text).map_err(|_| ())?;
    if text.len() as u64 > LARGEST { Err(()) } else { Ok(Some(text)) }
}

/// An interpreter's options that take their value as the next argument, so that argument
/// isn't the script: node's and bun's that a launcher may put first (`--require x.cjs`).
const SEPARATE_VALUE: &[&str] = &["-r", "--require", "--import", "--loader", "--experimental-loader", "-C", "--conditions",
                                  "--title", "--inspect-port", "--env-file", "--preload", "--cwd"];

/// The agent Corral knows on a command line, and where its own arguments start: the
/// agent's program, or an interpreter (node, bun, deno) running its script, as npm installs
/// Gemini CLI and Codex. The interpreter's own options and their values come before the
/// script, and bun's and deno's `run`; code given with -e or -p is no script.
pub fn agent_of(args: &[String]) -> Option<(&'static str, usize)> {
    let stem = |a: &str| Path::new(a).file_stem().and_then(|s| s.to_str()).unwrap_or("").to_string();
    let first = stem(args.first()?);
    let mut at = 0;
    if ["node", "nodejs", "bun", "deno"].contains(&first.as_str()) {
        at = 1;
        loop {
            let a = args.get(at)?.as_str();
            if ["-e", "--eval", "-p", "--print"].contains(&a) {
                return None;
            }
            at += match a {
                "run" if first == "bun" || first == "deno" => 1,
                _ if SEPARATE_VALUE.contains(&a) => 2,
                _ if a.starts_with('-') => 1,
                _ => break,
            };
        }
    }
    let agent = AGENTS.iter().map(|(cmd, _)| *cmd).find(|cmd| *cmd == stem(&args[at]))?;
    Some((agent, at + 1))
}

/// How the agent on this command line (a process's, or the one `corral config agent`
/// sets) treats its shell commands, run at `place`. None when it isn't an agent Corral knows.
pub fn of(args: &[String], place: &Place) -> Option<Permissions> {
    let (agent, from) = agent_of(args)?;
    // Its options, up to `--`, after which everything is text (a prompt, say).
    let opts: Vec<&str> = args[from..].iter().map(String::as_str).take_while(|a| *a != "--").collect();
    if let Some(flag) = skip_flag(agent, &opts) {
        let mode = match agent {
            "claude" => "bypassPermissions",
            "codex" => "danger-full-access",
            "gemini" => "yolo",
            "agy" => "always-proceed",
            _ => "allow",
        };
        return Some(Permissions::new(agent, Shell::Skips, mode, flag));
    }
    Some(match agent {
        "claude" => claude(&opts, place),
        "codex" => codex(&opts, place),
        "agy" => antigravity(&opts, place),
        "gemini" => gemini(&opts, place),
        "opencode" => opencode(&opts, place),
        _ => Permissions::new(agent, Shell::Unknown, "", ""),
    })
}

/// An option's value, `--name value`, `-n value` or `--name=value`, with the option as
/// written; the last one counts, as for the agents' own parsers.
fn value(opts: &[&str], long: &str, short: Option<&str>) -> Option<(String, String)> {
    values(opts, long, short).pop()
}

/// Every value of an option given more than once (Codex's `-c`), first to last, each with
/// the option as written.
fn values(opts: &[&str], long: &str, short: Option<&str>) -> Vec<(String, String)> {
    let mut found = Vec::new();
    for (i, a) in opts.iter().enumerate() {
        if *a == long || Some(*a) == short {
            if let Some(v) = opts.get(i + 1) {
                found.push((v.to_string(), format!("{a} {v}")));
            }
        } else if let Some(v) = a.strip_prefix(long).and_then(|r| r.strip_prefix('=')) {
            found.push((v.to_string(), a.to_string()));
        }
    }
    found
}

/// The flags that turn an agent's checks off, as written, as the agents' own --help gives
/// them (Claude Code 2.1.339, Antigravity 1.6.0, Gemini CLI 0.42.0, opencode 1.18.32) and Codex's source
/// (0.174.0). Gemini CLI's --yolo counts even where it goes back to default (a folder it
/// doesn't trust): toward fewer checks.
fn skip_flag(agent: &str, opts: &[&str]) -> Option<String> {
    let has = |flag: &str| opts.contains(&flag).then(|| flag.to_string());
    let set_to = |long: &str, short: Option<&str>, wanted: &str| value(opts, long, short).filter(|(v, _)| v == wanted).map(|(_, w)| w);
    match agent {
        "claude" => has("--dangerously-skip-permissions").or_else(|| set_to("--permission-mode", None, "bypassPermissions")),
        // Codex: both off at once, or its sandbox off with no approvals. The sandbox off
        // alone is read with its settings (codex): in a project you marked untrusted, it
        // still asks.
        "codex" => has("--dangerously-bypass-approvals-and-sandbox").or_else(|| has("--yolo")).or_else(|| {
            let sandbox = set_to("--sandbox", Some("-s"), "danger-full-access")?;
            Some(format!("{sandbox} {}", set_to("--ask-for-approval", Some("-a"), "never")?))
        }),
        "agy" => has("--dangerously-skip-permissions"),
        "gemini" => has("--yolo").or_else(|| has("-y")).or_else(|| set_to("--approval-mode", None, "yolo")),
        // --yolo and --dangerously-skip-permissions are opencode 2's other names for --auto.
        "opencode" => has("--auto").or_else(|| has("--yolo")).or_else(|| has("--dangerously-skip-permissions")),
        _ => None,
    }
}

/// Claude Code's mode, by what decides it, first to last: --permission-mode, then
/// `permissions.defaultMode` in its settings files, highest first (an organization's
/// managed settings, --settings, the project's local and shared settings, from which auto
/// and bypassPermissions don't take effect, then yours, under CLAUDE_CONFIG_DIR when set),
/// then its built-in default, auto. An allow rule for every Bash command (`Bash` or
/// `Bash(*)`) in any of them lets them all through unasked.
fn claude(opts: &[&str], place: &Place) -> Permissions {
    let shell_of = |mode: &str| match mode {
        "default" | "manual" | "plan" | "acceptEdits" | "dontAsk" => Shell::Asks,
        "auto" => Shell::Reviews,
        "bypassPermissions" => Shell::Skips,
        _ => Shell::Unknown,
    };
    // Each file, highest first: its name, whether it is the project's, and its text.
    let mut files: Vec<(String, bool, Text)> = Vec::new();
    let managed = claude_managed(place.root);
    // The drop-in folder is merged in alphabetical order over managed-settings.json, the
    // last one counting: highest first, it is read backwards.
    let mut dropins: Vec<PathBuf> = std::fs::read_dir(managed.join("managed-settings.d"))
        .map(|d| d.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "json")).collect())
        .unwrap_or_default();
    dropins.sort();
    for path in dropins.iter().rev().chain([managed.join("managed-settings.json")].iter()) {
        let (name, text) = place.read(path);
        files.push((name, false, text));
    }
    if let Some((settings, _)) = value(opts, "--settings", None) {
        if settings.trim_start().starts_with('{') {
            // Named, not quoted: settings given inline may hold keys (`env`), and the name
            // goes into `corral context`, which any agent in the workspace reads.
            files.push(("--settings {…}".into(), false, Ok(Some(settings))));
        } else {
            let path = place.cwd.map(|c| c.join(&settings)).unwrap_or_else(|| PathBuf::from(&settings));
            let (name, text) = place.read(&path);
            files.push((name, false, text));
        }
    }
    if let Some(cwd) = place.cwd {
        for name in [".claude/settings.local.json", ".claude/settings.json"] {
            let (name, text) = place.read(&cwd.join(name));
            files.push((name, true, text));
        }
    }
    let config = place.var("CLAUDE_CONFIG_DIR").map(PathBuf::from).unwrap_or_else(|| place.home.join(".claude"));
    let (name, text) = place.read(&config.join("settings.json"));
    files.push((name, false, text));

    let mut mode = value(opts, "--permission-mode", None);
    let mut every_bash = None;
    for (name, project, text) in files {
        let text = match text {
            Ok(Some(text)) => text,
            Ok(None) => continue,
            Err(()) => return Permissions::new("claude", Shell::Unknown, "", name),
        };
        let Ok(v) = json::parse(&text) else { return Permissions::new("claude", Shell::Unknown, "", name) };
        let perms = v.get("permissions");
        if mode.is_none() {
            if let Some(m) = perms.get("defaultMode").str().filter(|m| !(project && (*m == "auto" || *m == "bypassPermissions"))) {
                mode = Some((m.to_string(), name.clone()));
            }
        }
        if every_bash.is_none() && perms.get("allow").arr().iter().any(|r| matches!(r.str(), Some("Bash" | "Bash(*)"))) {
            every_bash = Some(name);
        }
    }
    let (mode, from) = mode.unwrap_or_else(|| ("auto".into(), "default".into()));
    match (shell_of(&mode), every_bash) {
        (Shell::Asks | Shell::Reviews, Some(file)) => Permissions::new("claude", Shell::Skips, "Bash", file),
        (shell, _) => Permissions::new("claude", shell, &mode, from),
    }
}

/// Antigravity's CLI, by what decides it: --settings over your settings file, key by key.
/// A rule for every command (`command(*)`), allow's before ask's, in `permissions` there, or
/// among the rules it shares with the Antigravity app or keeps for a project (agy_rules); then
/// `toolPermission`, whose `always-proceed` and `strict` count in every mode; then the mode
/// (--mode, or `agentMode`), auto unless you chose another. Out of auto, `toolPermission`
/// again: it asks, but in its sandbox when that one is `proceed-in-sandbox`. As its
/// documentation says and version 1.6.0 does; allow's rule let commands through also with
/// `strict`, and with the same rule in ask. An organization's settings come from its server.
fn antigravity(opts: &[&str], place: &Place) -> Permissions {
    let p = |shell, mode: &str, from: String| Permissions::new("agy", shell, mode, from);
    let mut files: Vec<(String, Text)> = Vec::new();
    if let Some((settings, _)) = value(opts, "--settings", None) {
        if settings.trim_start().starts_with('{') {
            // Named, not quoted, as Claude Code's: it may hold what isn't for others to read.
            files.push(("--settings {…}".into(), Ok(Some(settings))));
        } else {
            files.push(place.read(&place.cwd.map(|c| c.join(&settings)).unwrap_or_else(|| PathBuf::from(&settings))));
        }
    }
    files.push(place.read(&place.home.join(".gemini/antigravity-cli/settings.json")));
    let mut layers: Vec<Layer> = Vec::new();
    for (name, text) in files {
        let text = match text {
            Ok(Some(text)) => text,
            Ok(None) => continue,
            Err(()) => return p(Shell::Unknown, "", name),
        };
        let Ok(v) = json::parse(&text) else { return p(Shell::Unknown, "", name) };
        layers.push((name, v));
    }
    let set = |key: &str| layers.iter().find_map(|(name, v)| v.get(key).str().map(|s| (s.to_string(), name.clone())));
    let mut rules: Vec<Layer> = layers.iter().map(|(name, v)| (name.clone(), v.get("permissions").clone())).collect();
    // Rules Corral can't tell could only let more through: they leave in doubt that it asks,
    // never that it doesn't.
    let unsure = agy_rules(opts, place, &mut rules).err();
    let asks = |mode: &str, from: String| match &unsure {
        Some((rule, name)) => p(Shell::Unknown, rule, name.clone()),
        None => p(Shell::Asks, mode, from),
    };
    let every = |list: &str| rules.iter().find(|(_, v)| every_command(v, list)).map(|(name, _)| name.clone());
    let tool = set("toolPermission");
    if let Some(file) = every("allow") {
        return p(Shell::Skips, EVERY_COMMAND, file);
    }
    match &tool {
        Some((t, from)) if t == "always-proceed" => return p(Shell::Skips, t, from.clone()),
        Some((t, from)) if t == "strict" => return asks(t, from.clone()),
        _ => {}
    }
    if let Some(file) = every("ask") {
        return asks(EVERY_COMMAND, file);
    }
    let (mode, from) = value(opts, "--mode", None).or_else(|| set("agentMode")).unwrap_or_else(|| ("auto".into(), "default".into()));
    match mode.as_str() {
        "auto" => return p(Shell::Reviews, "auto", from),
        "" | "default" | "accept-edits" | "plan" => {}
        _ => return p(Shell::Unknown, "", from),
    }
    let sandbox = opts.contains(&"--sandbox")
        || layers.iter().map(|(_, v)| v.get("enableTerminalSandbox")).find(|v| !v.is_null()) == Some(&Value::Bool(true));
    match tool {
        Some((t, from)) if t == "proceed-in-sandbox" && sandbox => p(Shell::Reviews, &t, from),
        Some((t, from)) if t != "proceed-in-sandbox" && t != "request-review" => p(Shell::Unknown, "", from),
        _ => asks(if mode.is_empty() { "default" } else { &mode }, from),
    }
}

/// Adds to `rules` the permission rules Antigravity keeps out of its settings file, in ~/.gemini/config:
/// those it shares with its app (config.json), and those of the project it works in, one of
/// projects/*.json: --project's, by its id or name, or the one it starts in (the id in its
/// default_project_id.txt); none yet with --new-project. A conversation taken up again goes
/// on in its own project, which doesn't show from outside. Where they are and their keys
/// aren't documented: read from version 1.6.0, which ran a command with a rule in each. Err
/// is what Corral can't tell: a file it can't read, or, with the rule as its mode, one of a
/// project that lets every command run and may be the conversation's.
fn agy_rules(opts: &[&str], place: &Place, rules: &mut Vec<Layer>) -> Result<(), (&'static str, String)> {
    let config = place.home.join(".gemini/config");
    let read = |path: &Path| match place.read(path) {
        (_, Ok(None)) => Ok(None),
        (name, Ok(Some(text))) if text.trim().is_empty() => Ok(Some((name, Value::Null))),
        (name, Ok(Some(text))) => json::parse(&text).map(|v| Some((name.clone(), v))).map_err(|_| ("", name)),
        (name, Err(())) => Err(("", name)),
    };
    let grants = |(name, v): Layer| (name, v.get("permissionGrants").get("permissionGrants").clone());
    if let Some((name, v)) = read(&config.join("config.json"))? {
        rules.push((name, v.get("userSettings").get("globalPermissionGrants").clone()));
    }
    let projects = config.join("projects");
    // Every project's file: one that can't be read may be the one looked for.
    let all = || -> Result<Vec<Layer>, (&'static str, String)> {
        let mut files: Vec<PathBuf> = match std::fs::read_dir(&projects) {
            Ok(dir) => dir.flatten().map(|e| e.path()).filter(|f| f.extension().is_some_and(|e| e == "json")).collect(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(_) => return Err(("", "~/.gemini/config/projects".into())),
        };
        files.sort();
        files.iter().filter_map(|f| read(f).transpose()).collect()
    };
    let resumed = opts.iter().any(|a| ["--conversation", "--resume", "-r", "--continue", "-c"].contains(&a.split('=').next().unwrap_or(a)));
    if let Some((wanted, _)) = value(opts, "--project", None) {
        rules.extend(all()?.into_iter().find(|(_, v)| [v.get("id").str(), v.get("name").str()].contains(&Some(wanted.as_str()))).map(grants));
    } else if resumed {
        if let Some((name, _)) = all()?.into_iter().map(grants).find(|(_, v)| every_command(v, "allow")) {
            return Err((EVERY_COMMAND, name));
        }
    } else if !opts.contains(&"--new-project") {
        let id = match place.read(&place.home.join(".gemini/antigravity-cli/cache/default_project_id.txt")) {
            (_, Ok(id)) => id.map(|t| t.trim().to_string()).filter(|id| !id.is_empty() && !id.contains('/')),
            (name, Err(())) => return Err(("", name)),
        };
        rules.extend(read(&projects.join(format!("{}.json", id.as_deref().unwrap_or("default-cli-project"))))?.map(grants));
    }
    Ok(())
}

/// Antigravity's rule for every shell command.
const EVERY_COMMAND: &str = "command(*)";

/// Whether one of Antigravity's permission `rules`' lists (allow, ask) has that rule.
fn every_command(rules: &Value, list: &str) -> bool {
    rules.get(list).arr().iter().any(|r| r.str() == Some(EVERY_COMMAND))
}

/// Where Claude Code keeps an organization's managed settings, under the system's root.
fn claude_managed(root: &Path) -> PathBuf {
    if cfg!(target_os = "macos") {
        root.join("Library/Application Support/ClaudeCode")
    } else {
        root.join("etc/claude-code")
    }
}

/// opencode's permission for shell commands as a whole, by its layers of settings, lowest
/// first, the last one that says counting: yours (under XDG_CONFIG_HOME), OPENCODE_CONFIG,
/// the project's from its git folder down to where it runs (opencode.json, then the
/// .opencode folders), OPENCODE_CONFIG_CONTENT, and an organization's (/etc/opencode). At
/// the top of each, then for its default agent (build) in each: `permission`, opencode 1's (one
/// action for every tool, or bash's, whose `*` pattern is the one for every command), and
/// `permissions`, opencode 2's (rules for `shell`, the last that matches counting). With
/// nothing set, allow, its default; `autoaccept` in its cli.json (opencode 2) also accepts
/// what would ask. Only build's rules are read: when it starts another agent (--agent, or
/// `default_agent`, the last layer that sets it), whose rules may differ, built-in ones
/// included, Corral can't tell.
fn opencode(opts: &[&str], place: &Place) -> Permissions {
    let p = |shell, mode: &str, from: String| Permissions::new("opencode", shell, mode, from);
    // Permissions given whole in the environment: a form Corral doesn't read.
    if place.var("OPENCODE_PERMISSION").is_some() {
        return p(Shell::Unknown, "", "OPENCODE_PERMISSION".into());
    }
    let config = place.var("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| place.home.join(".config")).join("opencode");
    let both = |dir: &Path| ["opencode.json", "opencode.jsonc"].map(|n| dir.join(n));
    let mut paths: Vec<PathBuf> = both(&config).into();
    if let Some(file) = place.var("OPENCODE_CONFIG") {
        paths.push(PathBuf::from(file));
    }
    let project = project_dirs(place.cwd);
    paths.extend(project.iter().flat_map(|d| both(d)));
    paths.extend(project.iter().flat_map(|d| both(&d.join(".opencode"))));
    let mut layers: Vec<(String, Text)> = paths.iter().map(|f| place.read(f)).collect();
    if let Some(text) = place.var("OPENCODE_CONFIG_CONTENT") {
        layers.push(("OPENCODE_CONFIG_CONTENT".into(), Ok(Some(text.to_string()))));
    }
    layers.extend(both(&place.root.join("etc/opencode")).iter().map(|f| place.read(f)));

    let mut parsed = Vec::new();
    for (name, text) in layers {
        let text = match text {
            Ok(Some(text)) => text,
            Ok(None) => continue,
            Err(()) => return p(Shell::Unknown, "", name),
        };
        let Ok(v) = json::parse_jsonc(&text) else { return p(Shell::Unknown, "", name) };
        parsed.push((name, v));
    }
    // opencode merges the layers, then puts the agent's own rules after the ones at the
    // top: build's, from any layer, come after the top's, from every layer.
    let (mut action, mut from) = ("allow".to_string(), "default".to_string());
    for build in [false, true] {
        for (name, v) in &parsed {
            let scope = if build { v.get("agent").get("build") } else { v };
            if let Some(a) = shell_rule(scope) {
                (action, from) = (a.to_string(), name.clone());
            }
        }
    }
    let (cli, text) = place.read(&config.join("cli.json"));
    let Ok(text) = text else { return p(Shell::Unknown, "", cli) };
    if text.and_then(|t| json::parse_jsonc(&t).ok()).is_some_and(|v| v.get("session").get("permissions").str() == Some("autoaccept")) {
        return p(Shell::Skips, "autoaccept", cli);
    }
    let started = value(opts, "--agent", None)
        .or_else(|| parsed.iter().rev().find_map(|(name, v)| v.get("default_agent").str().map(|a| (a.to_string(), name.clone()))));
    if let Some((agent, from)) = started.filter(|(a, _)| a != "build") {
        return p(Shell::Unknown, &agent, from);
    }
    let shell = match action.as_str() {
        "allow" => Shell::Skips,
        "ask" | "deny" => Shell::Asks,
        _ => Shell::Unknown,
    };
    p(shell, &action, from)
}

/// What one scope of an opencode settings file says about every shell command, if it says.
fn shell_rule(scope: &Value) -> Option<&str> {
    let v1 = scope.get("permission");
    let mut found = match v1 {
        Value::Str(s) => Some(s.as_str()),
        // Patterns for some commands leave the others as they were: only `*` speaks for all.
        Value::Obj(_) => match v1.get("bash") {
            Value::Str(s) => Some(s.as_str()),
            Value::Null => v1.get("*").str(),
            bash => bash.get("*").str().or_else(|| v1.get("*").str()),
        },
        _ => None,
    };
    for rule in scope.get("permissions").arr() {
        let every = rule.get("resource").is_null() || rule.get("resource").str() == Some("*");
        if every && matches!(rule.get("action").str(), Some("shell" | "bash" | "*")) {
            found = rule.get("effect").str().or(found);
        }
    }
    found
}

/// The folders opencode reads a project's settings from: from the git folder above where
/// it runs down to there, or only there outside a git project.
fn project_dirs(cwd: Option<&Path>) -> Vec<PathBuf> {
    let Some(cwd) = cwd else { return Vec::new() };
    let mut dirs = Vec::new();
    for dir in cwd.ancestors() {
        dirs.push(dir.to_path_buf());
        if dir.join(".git").exists() {
            dirs.reverse();
            return dirs;
        }
    }
    vec![cwd.to_path_buf()]
}

/// Codex's approval policy and sandbox (Codex 0.174.0 and its source of 2026-12-08). Its
/// layers of settings, lowest first, the last that sets a key counting: the system's
/// (/etc/codex/config.toml), yours (~/.codex/config.toml, under CODEX_HOME when set), the
/// profile's file with --profile, the project's (.codex/config.toml from its root down to
/// where it runs, read only in a project you trust), `-c` and --approve-for-me, and an
/// organization's managed_config.toml; then --ask-for-approval and --sandbox. A command
/// that isn't dangerous runs unasked inside its sandbox (read-only or workspace-write,
/// `sandbox_mode` or `default_permissions`), with no sandbox at all with danger-full-access,
/// and asks only where Codex itself sets `untrusted`: for a project you marked untrusted.
/// With `approvals_reviewer = "auto_review"` a reviewer of its own, not you, answers when one
/// would leave the sandbox. With nothing set: workspace-write in a project you trust, or one
/// you marked untrusted, or out of any project in its interactive app; read-only otherwise.
/// What doesn't show from outside: a project trusted from a cloud or device-managed
/// configuration, and the limits an organization's requirements.toml puts on these.
fn codex(opts: &[&str], place: &Place) -> Permissions {
    let p = |shell, mode: &str, from: String| Permissions::new("codex", shell, mode, from);
    let home = place.var("CODEX_HOME").map(PathBuf::from).filter(|d| d.is_dir()).unwrap_or_else(|| place.home.join(".codex"));
    let etc = place.root.join("etc/codex");
    let cwd = place.cwd.map(|c| value(opts, "--cd", Some("-C")).map(|(d, _)| c.join(d)).unwrap_or_else(|| c.to_path_buf()));
    let read = |path: &Path| -> Result<Option<Layer>, String> {
        match place.read(path) {
            (_, Ok(None)) => Ok(None),
            (name, Ok(Some(text))) => crate::toml::parse(&text).map(|v| Some((name.clone(), v))).map_err(|_| name),
            (name, Err(())) => Err(name),
        }
    };
    // The layers below the project's and above it, each with its name, lowest first.
    let mut below = vec![etc.join("config.toml"), home.join("config.toml")];
    if let Some((profile, _)) = value(opts, "--profile", Some("-p")) {
        below.push(home.join(format!("{profile}.config.toml")));
    }
    let below: Vec<Layer> = match below.iter().map(|f| read(f)).collect::<Result<Vec<_>, _>>() {
        Ok(found) => found.into_iter().flatten().collect(),
        Err(name) => return p(Shell::Unknown, "", name),
    };
    let mut flags: Vec<Layer> = Vec::new();
    for (pair, _) in values(opts, "--config", Some("-c")) {
        // A value that isn't TOML is taken as text, as Codex does. Named by its key, never
        // quoted: a value may be a key or a token, and the name goes into `corral context`.
        let Some((key, v)) = pair.split_once('=') else { continue };
        let key = key.trim();
        let text = format!("\"{}\"", v.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n").replace('\r', "\\r"));
        match crate::toml::parse(&format!("{key} = {v}")).or_else(|_| crate::toml::parse(&format!("{key} = {text}"))) {
            Ok(layer) => flags.push((format!("-c {key}"), layer)),
            Err(_) => return p(Shell::Unknown, "", "-c".into()),
        }
    }
    if let Some(flag) = ["--approve-for-me", "--not-so-yolo"].into_iter().find(|f| opts.contains(f)) {
        let set = json::obj(vec![("approvals_reviewer", "auto_review".into()), ("approval_policy", "on-request".into()),
                                 ("sandbox_mode", "workspace-write".into())]);
        flags.push((flag.to_string(), set));
    }
    let above: Vec<Layer> = match read(&etc.join("managed_config.toml")) {
        Ok(managed) => flags.iter().cloned().chain(managed).collect(),
        Err(name) => return p(Shell::Unknown, "", name),
    };

    // Which projects you trust is read from every layer but the project's own.
    let trust_of = |dirs: &[&Path]| -> Option<String> {
        dirs.iter().flat_map(|d| [std::fs::canonicalize(d).unwrap_or_else(|_| d.to_path_buf()), d.to_path_buf()]).find_map(|d| {
            setting(below.iter().chain(&above), &["projects", &d.to_string_lossy(), "trust_level"]).and_then(|(v, _)| v.str().map(String::from))
        })
    };
    let markers: Vec<String> = setting(below.iter().chain(&above), &["project_root_markers"])
        .map(|(v, _)| v.arr().iter().filter_map(|m| m.str().map(String::from)).collect())
        .unwrap_or_else(|| vec![".git".into()]);
    let root = cwd.as_deref().and_then(|c| codex_project_root(c, &markers));
    let repo = cwd.as_deref().and_then(git_repo_root);
    let mut project: Vec<Layer> = Vec::new();
    if let Some(cwd) = cwd.as_deref() {
        let top = root.as_deref().unwrap_or(cwd);
        let mut dirs: Vec<&Path> = cwd.ancestors().take_while(|d| d.starts_with(top)).collect();
        dirs.reverse();
        for dir in dirs {
            let file = dir.join(".codex/config.toml");
            let own = dir.join(".codex") == home;
            let trusted = trust_of(&[dir, root.as_deref().unwrap_or(dir), repo.as_deref().unwrap_or(dir)]).as_deref() == Some("trusted");
            if !own && trusted {
                match read(&file) {
                    Ok(found) => project.extend(found),
                    Err(name) => return p(Shell::Unknown, "", name),
                }
            }
        }
    }
    let layers: Vec<&Layer> = below.iter().chain(&project).chain(&above).collect();

    // The sandbox: --sandbox; else default_permissions given with -c; else the highest
    // layer that names one, default_permissions over sandbox_mode in the same layer. Its
    // built-in permission profiles by their names, without the colon; None for one of
    // your own, or a name Codex doesn't take.
    let mode = |v: &Value, profile: bool| -> Option<&'static str> {
        match (v.str()?, profile) {
            (":read-only", true) | ("read-only", false) => Some("read-only"),
            (":workspace", true) => Some("workspace"),
            ("workspace-write", false) => Some("workspace-write"),
            (":danger-full-access", true) | ("danger-full-access", false) => Some("danger-full-access"),
            _ => None,
        }
    };
    let profile = |layer: &Layer| (!layer.1.get("default_permissions").is_null()).then(|| (mode(layer.1.get("default_permissions"), true), layer.0.clone()));
    let sandbox = value(opts, "--sandbox", Some("-s")).map(|(v, w)| (mode(&Value::Str(v), false), w))
        .or_else(|| flags.iter().rev().find_map(profile))
        .or_else(|| layers.iter().rev().find_map(|l| {
            profile(l).or_else(|| (!l.1.get("sandbox_mode").is_null()).then(|| (mode(l.1.get("sandbox_mode"), false), l.0.clone())))
        }));
    let here = trust_of(&[cwd.as_deref(), repo.as_deref()].into_iter().flatten().collect::<Vec<_>>());
    let approval = value(opts, "--ask-for-approval", Some("-a")).or_else(|| {
        setting(layers.iter().copied(), &["approval_policy"]).map(|(v, name)| {
            let shown = if v.get("granular").is_null() { v.str().unwrap_or("").to_string() } else { "granular".into() };
            (shown, name.to_string())
        })
    });
    let (sandbox, from) = sandbox.unwrap_or_else(|| {
        // Out of any project, Codex's interactive app starts in workspace-write; `codex
        // exec` doesn't.
        let outside = root.is_none() && !cwd.as_deref().is_some_and(|c| c.join(".codex/config.toml").exists())
            && !layers.iter().any(|l| ["sandbox_workspace_write", "permissions", "network"].iter().any(|k| !l.1.get(k).is_null()))
            && !opts.iter().any(|a| matches!(*a, "exec" | "e"));
        let workspace = here.is_some() || outside;
        (Some(if workspace { "workspace-write" } else { "read-only" }), "default".into())
    });
    let approval = match approval {
        Some((a, name)) => match a.as_str() {
            "on-request" | "on-failure" | "never" | "granular" => a,
            _ => return p(Shell::Unknown, "", name),
        },
        // Codex's own, for a project you marked untrusted: it asks before every command.
        None if here.as_deref() == Some("untrusted") => return p(Shell::Asks, "untrusted", "default".into()),
        None => "on-request".into(),
    };
    match sandbox {
        Some("danger-full-access") => p(Shell::Skips, "danger-full-access", from),
        Some(mode) => {
            let reviewer = setting(layers.iter().copied(), &["approvals_reviewer"])
                .filter(|(v, _)| matches!(v.str(), Some("auto_review" | "guardian_subagent")) && approval != "never");
            match reviewer {
                Some((_, name)) => p(Shell::Reviews, "auto_review", name.to_string()),
                None => p(Shell::Reviews, mode, from),
            }
        }
        // A permission profile of your own: Corral doesn't judge it.
        None => p(Shell::Unknown, "", from),
    }
}

/// The folder a Codex project starts at: the nearest one above `cwd` with one of its
/// markers (`project_root_markers`, .git by default, a .git folder only with a HEAD).
fn codex_project_root(cwd: &Path, markers: &[String]) -> Option<PathBuf> {
    cwd.ancestors().find(|dir| markers.iter().any(|m| {
        let path = dir.join(m);
        path.exists() && !(m == ".git" && path.is_dir() && !path.join("HEAD").exists())
    })).map(Path::to_path_buf)
}

/// The folder of the git repository that holds `cwd`, a worktree's main checkout for a
/// worktree, as Codex finds it to see whether you trust it.
fn git_repo_root(cwd: &Path) -> Option<PathBuf> {
    let dir = cwd.ancestors().find(|d| d.join(".git").exists())?;
    let dot_git = dir.join(".git");
    if dot_git.is_dir() {
        return Some(dir.to_path_buf());
    }
    // A worktree's .git is a file naming its folder in the main repository's .git.
    let main = text(&dot_git).ok().flatten().and_then(|text| {
        let git_dir = dir.join(text.lines().next()?.strip_prefix("gitdir:")?.trim());
        let common = self::text(&git_dir.join("commondir")).ok().flatten()?;
        let common = std::fs::canonicalize(git_dir.join(common.trim())).ok()?;
        Some(common.parent()?.to_path_buf())
    });
    Some(main.unwrap_or_else(|| dir.to_path_buf()))
}

/// Gemini CLI's approval mode (Gemini CLI 0.42.0 and 0.73's source). Its settings files
/// are merged lowest first, the last that sets a key counting: the system's defaults,
/// yours (in ~/.gemini, under GEMINI_CLI_HOME when set), the project's (.gemini/ where it
/// runs, read only in a folder it trusts), the system's (/etc/gemini-cli, or GeminiCli in
/// macOS's Application Support). The mode is --approval-mode's, else
/// `general.defaultApprovalMode`'s (where yolo is ignored), else default; in a folder it
/// doesn't trust, always default. In default, auto_edit and plan it asks before a shell
/// command, but for a few it knows only read; --yolo (skip_flag) runs them all. A rule that
/// allows every shell command lets them through in any mode: `run_shell_command` in
/// `tools.allowed` (or --allowed-tools) or, but in plan, `tools.core`; or a policy, yours
/// (~/.gemini/policies, or --policy and policyPaths, every file's) or the system's, for
/// run_shell_command or `*`, with decision allow and no command to match. Settings take
/// their $VARIABLES from the agent's environment, and one Corral can't see makes it
/// unknown. A project's policies and an extension's allow rules don't take effect. Gemini
/// CLI's sandbox doesn't count: its limits are in a profile or an image Corral doesn't judge.
fn gemini(opts: &[&str], place: &Place) -> Permissions {
    let p = |shell, mode: &str, from: String| Permissions::new("gemini", shell, mode, from);
    let dir = place.var("GEMINI_CLI_HOME").map(PathBuf::from).unwrap_or_else(|| place.home.to_path_buf()).join(".gemini");
    let system_dir = gemini_system(place.root);
    let system = place.var("GEMINI_CLI_SYSTEM_SETTINGS_PATH").map(PathBuf::from).unwrap_or_else(|| system_dir.join("settings.json"));
    let defaults = place.var("GEMINI_CLI_SYSTEM_DEFAULTS_PATH").map(PathBuf::from)
        .unwrap_or_else(|| system.parent().unwrap_or(&system_dir).join("system-defaults.json"));
    // A settings file's name and what it says; nothing when it isn't there, Err with its
    // name when Corral can't read it (Gemini CLI doesn't start with it so).
    let layer = |path: &Path| -> Result<Option<Layer>, String> {
        match place.read(path) {
            (_, Ok(None)) => Ok(None),
            (name, Ok(Some(text))) => json::parse_jsonc(&text).map(|v| Some((name.clone(), v))).map_err(|_| name),
            (name, Err(())) => Err(name),
        }
    };
    let read_all = || -> Result<(Vec<Layer>, Option<Layer>), String> {
        Ok((vec![layer(&defaults)?, layer(&dir.join("settings.json"))?].into_iter().flatten().collect(), layer(&system)?))
    };
    let (mut layers, system) = match read_all() {
        Ok(found) => found,
        Err(name) => return p(Shell::Unknown, "", name),
    };
    // Whether it trusts the folder is decided by these three, never by the project's.
    let trust_on = setting(layers.iter().chain(&system), &["security", "folderTrust", "enabled"]).is_none_or(|(v, _)| *v != Value::Bool(false));
    let trusted = match gemini_trusts(opts, place, &dir, trust_on) {
        Ok(t) => t,
        Err(name) => return p(Shell::Unknown, "", name),
    };
    if let Some(cwd) = place.cwd.filter(|c| trusted && *c != place.home) {
        match layer(&cwd.join(".gemini/settings.json")) {
            Ok(found) => layers.extend(found),
            Err(name) => return p(Shell::Unknown, "", name),
        }
    }
    layers.extend(system);

    let (mut mode, mut from) = match value(opts, "--approval-mode", None) {
        Some(flag) => flag,
        None => match setting(&layers, &["general", "defaultApprovalMode"]) {
            Some((v, name)) => match v.str().map(|s| gemini_env(s, place)) {
                Some(None) => return p(Shell::Unknown, "", name.to_string()),
                Some(Some(s)) if s == "yolo" => ("default".into(), "default".into()),
                Some(Some(s)) => (s, name.to_string()),
                None => (String::new(), name.to_string()),
            },
            None => ("default".into(), "default".into()),
        },
    };
    if !matches!(mode.as_str(), "default" | "auto_edit" | "plan") {
        return p(Shell::Unknown, "", from);
    }
    let plan_off = setting(&layers, &["general", "plan", "enabled"]).is_some_and(|(v, _)| *v == Value::Bool(false));
    if (!trusted && mode != "default") || (mode == "plan" && plan_off) {
        (mode, from) = ("default".into(), "default".into());
    }

    // A setting with a variable Corral can't put in: unknown, unless something else lets
    // every shell command through.
    let mut unsure: Option<String> = None;
    // What lets every shell command through unasked, whatever the mode.
    let is_shell = |t: &str| matches!(t, "run_shell_command" | "ShellTool");
    let names_shell = |key: &str, unsure: &mut Option<String>| -> Option<String> {
        let (v, name) = setting(&layers, &["tools", key])?;
        let (tools, missing) = gemini_strings(v, place);
        if tools.iter().any(|t| is_shell(t)) {
            return Some(name.to_string());
        }
        if missing {
            unsure.get_or_insert_with(|| name.to_string());
        }
        None
    };
    let flags: Vec<(String, String)> = values(opts, "--allowed-tools", None);
    let allowed = if flags.is_empty() {
        names_shell("allowed", &mut unsure)
    } else {
        flags.into_iter().find(|(v, _)| v.split(',').any(|t| is_shell(t.trim()))).map(|(_, w)| w)
    };
    if let Some(name) = allowed.or_else(|| (mode != "plan").then(|| names_shell("core", &mut unsure)).flatten()) {
        return p(Shell::Skips, "run_shell_command", name);
    }
    // The policies: the system's folder and the admin's own, then yours, which --policy or
    // policyPaths take the place of. Paths as Gemini CLI takes them: ~ for your home,
    // relative to the folder it runs in.
    // Each with whether one was given: one with a variable Corral can't put in still is.
    let paths = |flag: &str, key: &str, unsure: &mut Option<String>| -> (Vec<PathBuf>, bool) {
        let (given, named): (Vec<String>, bool) = match values(opts, flag, None) {
            // In settings, every file's list counts: Gemini CLI joins them (UNION).
            v if v.is_empty() => {
                let (mut all, mut seen, mut named) = (Vec::new(), std::collections::HashSet::new(), false);
                for (name, v) in &layers {
                    let (found, missing) = gemini_strings(v.get(key), place);
                    if missing {
                        unsure.get_or_insert_with(|| name.clone());
                    }
                    named |= missing || !found.is_empty();
                    all.extend(found.into_iter().filter(|s| seen.insert(s.clone())));
                }
                (all, named)
            }
            // Each flag takes a comma-separated list too (Gemini CLI's coerceCommaSeparated).
            v => {
                let all: Vec<String> = v.iter().flat_map(|(v, _)| v.split(',')).map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect();
                let named = !all.is_empty();
                (all, named)
            }
        };
        (given.iter().map(|s| match s.strip_prefix("~/") {
            Some(rest) => place.home.join(rest),
            None => place.cwd.map(|c| c.join(s)).unwrap_or_else(|| PathBuf::from(s)),
        }).collect(), named)
    };
    let mut dirs = vec![system_dir.join("policies")];
    dirs.extend(paths("--admin-policy", "adminPolicyPaths", &mut unsure).0);
    match paths("--policy", "policyPaths", &mut unsure) {
        (_, false) => dirs.push(dir.join("policies")),
        (yours, true) => dirs.extend(yours),
    }
    for path in dirs {
        let mut files: Vec<PathBuf> = match std::fs::read_dir(&path) {
            Ok(d) => d.flatten().map(|e| e.path()).filter(|f| f.extension().is_some_and(|e| e == "toml")).collect(),
            Err(_) => vec![path],
        };
        files.sort();
        for file in files {
            let (name, text) = place.read(&file);
            let text = match text {
                Ok(Some(text)) => text,
                Ok(None) => continue,
                Err(()) => return p(Shell::Unknown, "", name),
            };
            let Ok(v) = crate::toml::parse(&text) else { return p(Shell::Unknown, "", name) };
            if v.get("rule").arr().iter().any(|r| allows_every_shell(r, &mode)) {
                return p(Shell::Skips, "run_shell_command", name);
            }
        }
    }
    match unsure {
        Some(name) => p(Shell::Unknown, "", name),
        None => p(Shell::Asks, &mode, from),
    }
}

/// A string from Gemini CLI's settings with its variables ($NAME, ${NAME},
/// ${NAME:-default}) put in from the agent's environment, as Gemini CLI does when it reads
/// them. None when one isn't set there (a .env file may set it) or is empty with a default
/// (where versions differ).
fn gemini_env(s: &str, place: &Place) -> Option<String> {
    let mut out = String::new();
    let mut rest = s;
    // Once no brace closes, none further on does: not looked for again, so a long string
    // of "${" takes one pass.
    let mut closes = true;
    while let Some(at) = rest.find('$') {
        out.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        let (name, default, len) = match after.strip_prefix('{') {
            Some(inner) => match closes.then(|| inner.find('}')).flatten() {
                // The name ends at the first ":-" past its first character, else at the brace.
                Some(end) if end > 0 => {
                    let body = &inner[..end];
                    match body.char_indices().skip(1).find(|(k, _)| body[*k..].starts_with(":-")) {
                        Some((k, _)) => (&body[..k], Some(&body[k + 2..]), end + 2),
                        None => (body, None, end + 2),
                    }
                }
                Some(_) => (after, None, 0),
                None => {
                    closes = false;
                    (after, None, 0)
                }
            },
            None => {
                let n = after.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(after.len());
                (&after[..n], None, n)
            }
        };
        if len == 0 {
            out.push('$');
            rest = after;
            continue;
        }
        let set = place.env.iter().rev().find_map(|kv| kv.strip_prefix(name)?.strip_prefix('='));
        match (set, default) {
            (Some(v), None) => out.push_str(v),
            (Some(v), Some(_)) if !v.is_empty() => out.push_str(v),
            (None, Some(d)) => out.push_str(d),
            _ => return None,
        }
        rest = &after[len..];
    }
    out.push_str(rest);
    Some(out)
}

/// The strings in a list from Gemini CLI's settings, variables put in (gemini_env), and
/// whether one of them couldn't be.
fn gemini_strings(v: &Value, place: &Place) -> (Vec<String>, bool) {
    let mut missing = false;
    let found = v.arr().iter().filter_map(Value::str).filter_map(|s| {
        let r = gemini_env(s, place);
        missing |= r.is_none();
        r
    }).collect();
    (found, missing)
}

/// Where Gemini CLI keeps the system's settings and policies, under the system's root.
fn gemini_system(root: &Path) -> PathBuf {
    if cfg!(target_os = "macos") {
        root.join("Library/Application Support/GeminiCli")
    } else {
        root.join("etc/gemini-cli")
    }
}

/// A key's value in the last of `layers` that sets it, and that layer's name.
fn setting<'v>(layers: impl IntoIterator<Item = &'v Layer>, path: &[&str]) -> Option<(&'v Value, &'v str)> {
    layers.into_iter().filter_map(|(name, v)| {
        let found = path.iter().fold(v, |v, k| v.get(k));
        (!found.is_null()).then_some((found, name.as_str()))
    }).last()
}

/// Whether Gemini CLI trusts the folder it runs in: by --skip-trust or
/// GEMINI_CLI_TRUST_WORKSPACE=true; always with folder trust off; otherwise by the longest
/// rule in trustedFolders.json whose folder holds it (TRUST_PARENT's is the one above it),
/// and not without one. Err with the file's name when Corral can't read it. What doesn't
/// show from outside: an IDE's trust, and a GEMINI_CLI_TRUST_WORKSPACE from a .env file.
fn gemini_trusts(opts: &[&str], place: &Place, dir: &Path, trust_on: bool) -> Result<bool, String> {
    if opts.contains(&"--skip-trust") || place.var("GEMINI_CLI_TRUST_WORKSPACE") == Some("true") || !trust_on {
        return Ok(true);
    }
    let Some(cwd) = place.cwd else { return Ok(false) };
    let file = place.var("GEMINI_CLI_TRUSTED_FOLDERS_PATH").map(PathBuf::from).unwrap_or_else(|| dir.join("trustedFolders.json"));
    let (name, text) = place.read(&file);
    let text = match text {
        Ok(Some(text)) => text,
        Ok(None) => return Ok(false),
        Err(()) => return Err(name),
    };
    let Ok(Value::Obj(rules)) = json::parse_jsonc(&text) else { return Err(name) };
    // Paths as the system resolves them; a Mac's disk doesn't mind case.
    let real = |p: &Path| {
        let p = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        if cfg!(target_os = "macos") { PathBuf::from(p.to_string_lossy().to_lowercase()) } else { p }
    };
    let here = real(cwd);
    let mut best: Option<(usize, bool)> = None;
    for (rule, level) in &rules {
        let (folder, trusts) = match level.str() {
            Some("TRUST_FOLDER") => (Path::new(rule), true),
            Some("TRUST_PARENT") => (Path::new(rule).parent().unwrap_or(Path::new(rule)), true),
            Some("DO_NOT_TRUST") => (Path::new(rule), false),
            _ => return Err(name),
        };
        if here.starts_with(real(folder)) && best.is_none_or(|(len, _)| rule.len() > len) {
            best = Some((rule.len(), trusts));
        }
    }
    Ok(best.is_some_and(|(_, trusts)| trusts))
}

/// Whether a rule of a Gemini CLI policy (`[[rule]]`) allows every shell command in `mode`:
/// for run_shell_command or every tool, with nothing that narrows it.
fn allows_every_shell(rule: &Value, mode: &str) -> bool {
    let tools: Vec<&str> = match rule.get("toolName") {
        Value::Arr(a) => a.iter().filter_map(Value::str).collect(),
        v => v.str().into_iter().collect(),
    };
    // Policies name auto_edit as autoEdit.
    let mode = if mode == "auto_edit" { "autoEdit" } else { mode };
    let modes = rule.get("modes").arr();
    tools.iter().any(|t| matches!(*t, "run_shell_command" | "*"))
        && rule.get("decision").str() == Some("allow")
        && ["commandPrefix", "commandRegex", "argsPattern", "mcpName", "subagent", "toolAnnotations"].iter().all(|k| rule.get(k).is_null())
        && *rule.get("interactive") != Value::Bool(false)
        && (modes.is_empty() || modes.iter().any(|m| m.str() == Some(mode)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder for a test, empty, removed when the test ends.
    fn folder(name: &str) -> crate::testdir::Gone {
        crate::testdir::Gone::empty(std::env::temp_dir().join(format!("corral-perms-{}-{name}", std::process::id())))
    }

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn words(line: &str) -> Vec<String> {
        line.split_whitespace().map(String::from).collect()
    }

    /// The state of `line` in a test folder: its home (`home/`), the agent's folder
    /// (`home/proj`), the system's root (`root/`) and an environment.
    fn state(dir: &Path, line: &str, env: &[&str]) -> Option<(Shell, String, String)> {
        let env: Vec<String> = env.iter().map(|s| s.to_string()).collect();
        let (home, root, cwd) = (dir.join("home"), dir.join("root"), dir.join("home/proj"));
        let place = Place { home: &home, cwd: Some(&cwd), env: &env, root: &root };
        of(&words(line), &place).map(|p| (p.shell, p.mode, p.from))
    }

    fn st(shell: Shell, mode: &str, from: &str) -> Option<(Shell, String, String)> {
        Some((shell, mode.to_string(), from.to_string()))
    }

    /// Each agent's flags that turn its permission checks off, as written, and nothing
    /// else, so the warning is never cried for an agent that still asks.
    #[test]
    fn the_flags_that_turn_checks_off() {
        let flag = |line: &str| {
            let args = words(line);
            let (agent, at) = agent_of(&args)?;
            let opts: Vec<&str> = args[at..].iter().map(String::as_str).take_while(|a| *a != "--").collect();
            skip_flag(agent, &opts).map(|f| format!("{agent}: {f}"))
        };
        assert_eq!(flag("claude --dangerously-skip-permissions"), Some("claude: --dangerously-skip-permissions".into()));
        assert_eq!(flag("/home/u/.local/bin/claude --resume abc --permission-mode bypassPermissions"),
                   Some("claude: --permission-mode bypassPermissions".into()));
        assert_eq!(flag("claude --permission-mode=bypassPermissions"), Some("claude: --permission-mode=bypassPermissions".into()));
        // Gemini CLI and Codex as npm installs them: node running their script.
        assert_eq!(flag("node /home/u/.nvm/versions/node/v24.13.1/bin/gemini --yolo"), Some("gemini: --yolo".into()));
        assert_eq!(flag("node --max-old-space-size=8192 /usr/bin/gemini -y"), Some("gemini: -y".into()));
        // The interpreter's options with their values, and bun's or deno's `run`, come first.
        assert_eq!(flag("node --require /tmp/hook.cjs /usr/bin/gemini --yolo"), Some("gemini: --yolo".into()));
        assert_eq!(flag("node -r hook.cjs --import ./x.mjs --no-warnings /usr/lib/node_modules/@openai/codex/bin/codex.js --yolo"),
                   Some("codex: --yolo".into()));
        assert_eq!(flag("bun run --preload ./p.ts /home/u/.bun/bin/gemini --yolo"), Some("gemini: --yolo".into()));
        assert_eq!(flag("deno run -A /x/gemini --yolo"), Some("gemini: --yolo".into()));
        assert_eq!(flag("/home/u/.local/bin/agy --mode auto --dangerously-skip-permissions"), Some("agy: --dangerously-skip-permissions".into()));
        assert_eq!(flag("gemini --approval-mode yolo"), Some("gemini: --approval-mode yolo".into()));
        assert_eq!(flag("codex --yolo"), Some("codex: --yolo".into()));
        assert_eq!(flag("node /usr/lib/node_modules/@openai/codex/bin/codex.js --dangerously-bypass-approvals-and-sandbox"),
                   Some("codex: --dangerously-bypass-approvals-and-sandbox".into()));
        assert_eq!(flag("codex -s danger-full-access -a never"), Some("codex: -s danger-full-access -a never".into()));
        assert_eq!(flag("codex --sandbox=danger-full-access --ask-for-approval=never"),
                   Some("codex: --sandbox=danger-full-access --ask-for-approval=never".into()));
        assert_eq!(flag("opencode --auto"), Some("opencode: --auto".into()));
        assert_eq!(flag("opencode --yolo"), Some("opencode: --yolo".into()));
        for none in ["claude", "claude --resume 2be16374-a9be-4e10-b324-f6a42b984c03", "claude --allow-dangerously-skip-permissions",
                     "claude --permission-mode acceptEdits", "claude --permission-mode auto", "claude -p --dangerously-skip-permissions-x",
                     "agy", "agy --mode auto", "agy --sandbox",
                     "gemini", "gemini --approval-mode auto_edit", "gemini --sandbox",
                     "codex", "codex -a never", "codex --sandbox danger-full-access", "codex --sandbox workspace-write -a never",
                     "opencode", "opencode run hello"] {
            assert_eq!(flag(none), None, "{none}");
        }
        // After `--` it is text, such as a prompt.
        assert_eq!(flag("claude -- --dangerously-skip-permissions"), None);
    }

    /// Only the agents Corral knows, and the flag must be the agent's own, not the
    /// interpreter's or another program's.
    #[test]
    fn only_agents_corral_knows() {
        let dir = folder("known");
        for line in ["aider --yes-always", "vim --yolo", "node script.js --yolo", "node", "node --require", "", "bash -c claude --dangerously-skip-permissions",
                     "node -e require('x') gemini --yolo", "node --require gemini.cjs script.js --yolo", "node run gemini --yolo"] {
            assert_eq!(state(&dir, line, &[]), None, "{line}");
        }
        // Each one Corral knows has a state, from its flags first.
        assert_eq!(state(&dir, "gemini --yolo", &[]), st(Shell::Skips, "yolo", "--yolo"));
        for line in AGENTS.iter().map(|(cmd, _)| *cmd) {
            assert!(state(&dir, line, &[]).is_some_and(|(shell, _, from)| shell != Shell::Unknown && !from.is_empty()), "{line}");
        }
    }

    /// Claude Code: the flag, then the settings files highest first, then auto, its
    /// built-in default since 2.1.283.
    #[test]
    fn claude_codes_mode() {
        let dir = folder("claude");
        let (user, project) = (dir.join("home/.claude/settings.json"), dir.join("home/proj/.claude/settings.json"));
        assert_eq!(state(&dir, "claude", &[]), st(Shell::Reviews, "auto", "default"));
        assert_eq!(state(&dir, "claude --dangerously-skip-permissions", &[]), st(Shell::Skips, "bypassPermissions", "--dangerously-skip-permissions"));
        assert_eq!(state(&dir, "claude --permission-mode plan", &[]), st(Shell::Asks, "plan", "--permission-mode plan"));
        write(&user, r#"{"permissions": {"defaultMode": "default"}}"#);
        assert_eq!(state(&dir, "claude --resume x", &[]), st(Shell::Asks, "default", "~/.claude/settings.json"));
        assert_eq!(state(&dir, "claude --permission-mode auto", &[]), st(Shell::Reviews, "auto", "--permission-mode auto"));
        // A project's settings can't start it in auto or bypassPermissions; other modes, yes.
        write(&project, r#"{"permissions": {"defaultMode": "bypassPermissions"}}"#);
        assert_eq!(state(&dir, "claude", &[]), st(Shell::Asks, "default", "~/.claude/settings.json"));
        write(&project, r#"{"permissions": {"defaultMode": "acceptEdits"}}"#);
        assert_eq!(state(&dir, "claude", &[]), st(Shell::Asks, "acceptEdits", "~/proj/.claude/settings.json"));
        // An organization's managed settings come first, the drop-in folder over the file,
        // where the system keeps them (/etc/claude-code; on macOS, /Library/Application Support).
        let managed = claude_managed(&dir.join("root"));
        write(&managed.join("managed-settings.json"), r#"{"permissions": {"defaultMode": "plan"}}"#);
        assert_eq!(state(&dir, "claude", &[]).unwrap().1, "plan");
        write(&managed.join("managed-settings.d/10-a.json"), r#"{"permissions": {"defaultMode": "dontAsk"}}"#);
        write(&managed.join("managed-settings.d/20-b.json"), r#"{"permissions": {"defaultMode": "auto"}}"#);
        assert_eq!(state(&dir, "claude", &[]), st(Shell::Reviews, "auto", &managed.join("managed-settings.d/20-b.json").display().to_string()));
        std::fs::remove_dir_all(dir.join("root")).unwrap();
        // Your settings under CLAUDE_CONFIG_DIR, and --settings, a file or JSON.
        std::fs::remove_file(&project).unwrap();
        write(&dir.join("home/alt/settings.json"), r#"{"permissions": {"defaultMode": "bypassPermissions"}}"#);
        assert_eq!(state(&dir, "claude", &[&format!("CLAUDE_CONFIG_DIR={}", dir.join("home/alt").display())]),
                   st(Shell::Skips, "bypassPermissions", "~/alt/settings.json"));
        assert_eq!(state(&dir, r#"claude --settings {"permissions":{"defaultMode":"auto"}}"#, &[]).unwrap().0, Shell::Reviews);
        // Settings given inline are named, never quoted: they may hold a key, and what
        // set the mode goes into `corral context`.
        let key = r#"claude --settings {"env":{"ANTHROPIC_API_KEY":"sk-ant-secret"},"permissions":{"defaultMode":"plan"}}"#;
        assert_eq!(state(&dir, key, &[]), st(Shell::Asks, "plan", "--settings {…}"));
        assert_eq!(state(&dir, r#"claude --settings {"env":{"ANTHROPIC_API_KEY":"sk-ant-secret"},"#, &[]), st(Shell::Unknown, "", "--settings {…}"));
        write(&dir.join("home/proj/s.json"), r#"{"permissions": {"defaultMode": "plan"}}"#);
        assert_eq!(state(&dir, "claude --settings s.json", &[]), st(Shell::Asks, "plan", "~/proj/s.json"));
        // An allow rule for every Bash command lets them all through, whatever the mode.
        write(&project, r#"{"permissions": {"allow": ["Bash(npm test *)", "Bash(*)"]}}"#);
        assert_eq!(state(&dir, "claude", &[]), st(Shell::Skips, "Bash", "~/proj/.claude/settings.json"));
        write(&project, r#"{"permissions": {"allow": ["Bash(npm test *)"]}}"#);
        assert_eq!(state(&dir, "claude", &[]), st(Shell::Asks, "default", "~/.claude/settings.json"));
        // Settings it can't read: Corral can't tell.
        write(&project, "{ not json");
        assert_eq!(state(&dir, "claude", &[]), st(Shell::Unknown, "", "~/proj/.claude/settings.json"));
        write(&project, r#"{"permissions": {"defaultMode": "someNewMode"}}"#);
        assert_eq!(state(&dir, "claude", &[]).unwrap().0, Shell::Unknown);
    }

    /// opencode: allow by default; the last layer that says what shell commands do counts,
    /// in opencode 1's form and in opencode 2's.
    #[test]
    fn opencodes_permission() {
        let dir = folder("opencode");
        let global = dir.join("home/.config/opencode/opencode.json");
        assert_eq!(state(&dir, "opencode", &[]), st(Shell::Skips, "allow", "default"));
        assert_eq!(state(&dir, "opencode --auto", &[]), st(Shell::Skips, "allow", "--auto"));
        write(&global, r#"{"permission": "ask"}"#);
        assert_eq!(state(&dir, "opencode", &[]), st(Shell::Asks, "ask", "~/.config/opencode/opencode.json"));
        write(&global, r#"{"permission": {"edit": "ask"}}"#);
        assert_eq!(state(&dir, "opencode", &[]), st(Shell::Skips, "allow", "default"));
        write(&global, r#"{"permission": {"bash": {"*": "ask", "git status": "allow"}}}"#);
        assert_eq!(state(&dir, "opencode", &[]).unwrap().0, Shell::Asks);
        write(&global, r#"{"permission": {"*": "ask", "bash": {"git *": "allow"}}}"#);
        assert_eq!(state(&dir, "opencode", &[]).unwrap().0, Shell::Asks);
        write(&global, r#"{"agent": {"build": {"permission": {"bash": "deny"}}}}"#);
        assert_eq!(state(&dir, "opencode", &[]).unwrap().1, "deny");
        // build's rules, from any layer, come after the top's from every layer, as
        // `opencode debug agent build` (1.18.32) shows them.
        std::fs::create_dir_all(dir.join("home/proj/.git")).unwrap();
        write(&global, r#"{"agent": {"build": {"permission": {"bash": "allow"}}}}"#);
        write(&dir.join("home/proj/opencode.json"), r#"{"permission": {"bash": "ask"}}"#);
        assert_eq!(state(&dir, "opencode", &[]), st(Shell::Skips, "allow", "~/.config/opencode/opencode.json"));
        write(&global, r#"{"permission": {"bash": "allow"}}"#);
        write(&dir.join("home/proj/opencode.json"), r#"{"agent": {"build": {"permission": {"bash": "ask"}}}}"#);
        assert_eq!(state(&dir, "opencode", &[]), st(Shell::Asks, "ask", "~/proj/opencode.json"));
        std::fs::remove_file(dir.join("home/proj/opencode.json")).unwrap();
        std::fs::remove_dir_all(dir.join("home/proj/.git")).unwrap();
        // A project's settings, JSONC included, over yours; the git folder's, then the folder's own.
        std::fs::create_dir_all(dir.join("home/.git")).unwrap();
        write(&global, r#"{"permission": {"bash": "ask"}}"#);
        write(&dir.join("home/opencode.jsonc"), "{\n  // the project's\n  \"permission\": {\"bash\": \"allow\",},\n}");
        assert_eq!(state(&dir, "opencode", &[]), st(Shell::Skips, "allow", "~/opencode.jsonc"));
        write(&dir.join("home/proj/.opencode/opencode.json"), r#"{"permissions": [{"action": "shell", "resource": "*", "effect": "ask"}]}"#);
        assert_eq!(state(&dir, "opencode", &[]), st(Shell::Asks, "ask", "~/proj/.opencode/opencode.json"));
        // Rules for some commands only don't speak for all of them.
        write(&dir.join("home/proj/.opencode/opencode.json"), r#"{"permissions": [{"action": "shell", "resource": "git *", "effect": "ask"}]}"#);
        assert_eq!(state(&dir, "opencode", &[]).unwrap().0, Shell::Skips);
        // The environment's settings, over the project's; then an organization's.
        assert_eq!(state(&dir, "opencode", &[r#"OPENCODE_CONFIG_CONTENT={"permission":"ask"}"#]), st(Shell::Asks, "ask", "OPENCODE_CONFIG_CONTENT"));
        write(&dir.join("root/etc/opencode/opencode.json"), r#"{"permission": {"bash": "deny"}}"#);
        assert_eq!(state(&dir, "opencode", &[r#"OPENCODE_CONFIG_CONTENT={"permission":"ask"}"#]).unwrap().1, "deny");
        std::fs::remove_dir_all(dir.join("root")).unwrap();
        // cli.json's autoaccept accepts what would ask.
        write(&dir.join("home/alt/opencode/cli.json"), r#"{"session": {"permissions": "autoaccept"}}"#);
        write(&dir.join("home/alt/opencode/opencode.json"), r#"{"permission": "ask"}"#);
        let xdg = format!("XDG_CONFIG_HOME={}", dir.join("home/alt").display());
        std::fs::remove_file(dir.join("home/opencode.jsonc")).unwrap();
        std::fs::remove_file(dir.join("home/proj/.opencode/opencode.json")).unwrap();
        assert_eq!(state(&dir, "opencode", &[&xdg]), st(Shell::Skips, "autoaccept", "~/alt/opencode/cli.json"));
        // Another agent than build, by --agent or default_agent (the last layer's): its
        // rules may differ, a built-in agent's too.
        std::fs::remove_file(dir.join("home/alt/opencode/cli.json")).unwrap();
        assert_eq!(state(&dir, "opencode --agent plan", &[]), st(Shell::Unknown, "plan", "--agent plan"));
        assert_eq!(state(&dir, "opencode --agent=build", &[]).unwrap().0, Shell::Asks);
        write(&dir.join("home/proj/opencode.json"), r#"{"default_agent": "mine", "agent": {"mine": {"mode": "primary"}}}"#);
        assert_eq!(state(&dir, "opencode", &[]), st(Shell::Unknown, "mine", "~/proj/opencode.json"));
        assert_eq!(state(&dir, "opencode", &[r#"OPENCODE_CONFIG_CONTENT={"default_agent":"build"}"#]).unwrap().0, Shell::Asks);
        std::fs::remove_file(dir.join("home/proj/opencode.json")).unwrap();
        // What Corral can't read: a broken file, or permissions given whole in the environment.
        write(&global, "{ \"permission\": ");
        assert_eq!(state(&dir, "opencode", &[]), st(Shell::Unknown, "", "~/.config/opencode/opencode.json"));
        assert_eq!(state(&dir, "opencode", &[r#"OPENCODE_PERMISSION={"bash":"ask"}"#]), st(Shell::Unknown, "", "OPENCODE_PERMISSION"));
    }

    /// A settings file that isn't a regular file of a megabyte at most, what it links to
    /// included, isn't read: one that never ends or never answers would hold up the
    /// context, doctor and the border. Corral can't tell then; a link to a file is read.
    #[test]
    fn only_small_regular_settings_files_are_read() {
        let dir = folder("files");
        let (claude, opencode) = (dir.join("home/proj/.claude/settings.json"), dir.join("home/proj/opencode.json"));
        std::fs::create_dir_all(claude.parent().unwrap()).unwrap();
        let unknown = |line: &str, file: &str| assert_eq!(state(&dir, line, &[]), st(Shell::Unknown, "", file), "{line}: {file}");
        std::os::unix::fs::symlink("/dev/zero", &claude).unwrap();
        unknown("claude", "~/proj/.claude/settings.json");
        std::fs::remove_file(&claude).unwrap();
        let fifo = |path: &Path| {
            let made = std::process::Command::new("mkfifo").arg(path).status();
            assert!(made.is_ok_and(|s| s.success()), "mkfifo");
        };
        fifo(&claude);
        unknown("claude", "~/proj/.claude/settings.json");
        std::fs::remove_file(&claude).unwrap();
        write(&claude, &format!(r#"{{"permissions": {{"defaultMode": "plan"}}, "x": "{}"}}"#, " ".repeat(LARGEST as usize)));
        unknown("claude", "~/proj/.claude/settings.json");
        write(&dir.join("home/real.json"), r#"{"permissions": {"defaultMode": "plan"}}"#);
        std::fs::remove_file(&claude).unwrap();
        std::os::unix::fs::symlink(dir.join("home/real.json"), &claude).unwrap();
        assert_eq!(state(&dir, "claude", &[]), st(Shell::Asks, "plan", "~/proj/.claude/settings.json"));
        fifo(&opencode);
        unknown("opencode", "~/proj/opencode.json");
        std::fs::remove_file(&opencode).unwrap();
        std::fs::create_dir_all(dir.join("home/.config/opencode")).unwrap();
        fifo(&dir.join("home/.config/opencode/cli.json"));
        unknown("opencode", "~/.config/opencode/cli.json");
        std::fs::create_dir_all(dir.join("home/.codex")).unwrap();
        fifo(&dir.join("home/.codex/config.toml"));
        unknown("codex", "~/.codex/config.toml");
        std::fs::create_dir_all(dir.join("home/.gemini/policies")).unwrap();
        fifo(&dir.join("home/.gemini/trustedFolders.json"));
        unknown("gemini", "~/.gemini/trustedFolders.json");
        std::fs::remove_file(dir.join("home/.gemini/trustedFolders.json")).unwrap();
        std::os::unix::fs::symlink("/dev/zero", dir.join("home/.gemini/policies/zero.toml")).unwrap();
        unknown("gemini", "~/.gemini/policies/zero.toml");
        std::fs::create_dir_all(dir.join("home/.gemini/settings.json")).unwrap();
        unknown("gemini", "~/.gemini/settings.json");
    }

    /// Antigravity: auto unless you chose another mode, and what counts in every mode: its
    /// `toolPermission` set to never or always ask, and a rule for every command. As its
    /// version 1.6.0 ran, or didn't, one command with each of these.
    #[test]
    fn antigravitys_mode() {
        let dir = folder("agy");
        let (user, at) = (dir.join("home/.gemini/antigravity-cli/settings.json"), "~/.gemini/antigravity-cli/settings.json");
        assert_eq!(state(&dir, "agy", &[]), st(Shell::Reviews, "auto", "default"));
        assert_eq!(state(&dir, "agy --dangerously-skip-permissions", &[]), st(Shell::Skips, "always-proceed", "--dangerously-skip-permissions"));
        assert_eq!(state(&dir, "agy --mode accept-edits", &[]), st(Shell::Asks, "accept-edits", "--mode accept-edits"));
        assert_eq!(state(&dir, "agy --mode plan", &[]), st(Shell::Asks, "plan", "--mode plan"));
        assert_eq!(state(&dir, "agy --mode other", &[]), st(Shell::Unknown, "", "--mode other"));
        // Your settings: other keys and narrow rules change nothing.
        write(&user, r#"{"model": "Gemini 4 Carbon (High)", "permissions": {"allow": ["command(npm run)", "command(head)"]}}"#);
        assert_eq!(state(&dir, "agy", &[]), st(Shell::Reviews, "auto", "default"));
        write(&user, r#"{"agentMode": ""}"#);
        assert_eq!(state(&dir, "agy", &[]), st(Shell::Asks, "default", at));
        assert_eq!(state(&dir, "agy --mode auto", &[]), st(Shell::Reviews, "auto", "--mode auto"));
        // Never asking and always asking count in every mode.
        write(&user, r#"{"toolPermission": "always-proceed"}"#);
        assert_eq!(state(&dir, "agy --mode accept-edits", &[]), st(Shell::Skips, "always-proceed", at));
        write(&user, r#"{"toolPermission": "strict"}"#);
        assert_eq!(state(&dir, "agy --mode auto", &[]), st(Shell::Asks, "strict", at));
        // In its sandbox only when that is on.
        write(&user, r#"{"agentMode": "", "toolPermission": "proceed-in-sandbox"}"#);
        assert_eq!(state(&dir, "agy", &[]).unwrap().0, Shell::Asks);
        assert_eq!(state(&dir, "agy --sandbox", &[]), st(Shell::Reviews, "proceed-in-sandbox", at));
        write(&user, r#"{"agentMode": "", "toolPermission": "proceed-in-sandbox", "enableTerminalSandbox": true}"#);
        assert_eq!(state(&dir, "agy", &[]).unwrap().0, Shell::Reviews);
        assert_eq!(state(&dir, r#"agy --settings {"enableTerminalSandbox":false}"#, &[]).unwrap().0, Shell::Asks);
        // A rule for every command.
        write(&user, r#"{"permissions": {"ask": ["command(*)"]}}"#);
        assert_eq!(state(&dir, "agy", &[]), st(Shell::Asks, "command(*)", at));
        write(&user, r#"{"toolPermission": "strict", "permissions": {"allow": ["command(*)"], "ask": ["command(*)"]}}"#);
        assert_eq!(state(&dir, "agy", &[]), st(Shell::Skips, "command(*)", at));
        // The same rule among those it shares with its app, and in the project it works in:
        // the CLI's own, or --project's, by id or name. Another project's doesn't count.
        write(&user, r#"{"agentMode": ""}"#);
        let (shared, own) = (dir.join("home/.gemini/config/config.json"), dir.join("home/.gemini/config/projects/default-cli-project.json"));
        write(&shared, r#"{"plugins": {}, "userSettings": {"globalPermissionGrants": {"allow": ["command(*)"]}}}"#);
        assert_eq!(state(&dir, "agy", &[]), st(Shell::Skips, "command(*)", "~/.gemini/config/config.json"));
        write(&shared, r#"{"userSettings": {"globalPermissionGrants": {"allow": ["command(git)"]}}}"#);
        assert_eq!(state(&dir, "agy", &[]), st(Shell::Asks, "default", at));
        write(&own, r#"{"id": "default-cli-project", "permissionGrants": {"permissionGrants": {"allow": ["command(*)"]}}}"#);
        assert_eq!(state(&dir, "agy", &[]), st(Shell::Skips, "command(*)", "~/.gemini/config/projects/default-cli-project.json"));
        write(&own, r#"{"id": "default-cli-project"}"#);
        write(&own.with_file_name("1-2.json"), r#"{"id": "1-2", "name": "toy", "permissionGrants": {"permissionGrants": {"allow": ["command(*)"]}}}"#);
        assert_eq!(state(&dir, "agy", &[]), st(Shell::Asks, "default", at));
        for chosen in ["agy --project 1-2", "agy --project=toy"] {
            assert_eq!(state(&dir, chosen, &[]), st(Shell::Skips, "command(*)", "~/.gemini/config/projects/1-2.json"), "{chosen}");
        }
        // The project it starts in, when that isn't the CLI's own; a new one has no rules.
        let started = dir.join("home/.gemini/antigravity-cli/cache/default_project_id.txt");
        write(&started, "1-2\n");
        assert_eq!(state(&dir, "agy", &[]), st(Shell::Skips, "command(*)", "~/.gemini/config/projects/1-2.json"));
        assert_eq!(state(&dir, "agy --new-project", &[]), st(Shell::Asks, "default", at));
        write(&started, "default-cli-project");
        // A conversation goes on in its own project: can't tell, while one lets every command run.
        for resumed in ["agy --conversation x", "agy --conversation=x", "agy --resume x", "agy -r x", "agy --continue", "agy -c"] {
            assert_eq!(state(&dir, resumed, &[]), st(Shell::Unknown, "command(*)", "~/.gemini/config/projects/1-2.json"), "{resumed}");
        }
        // What lets its commands through whatever the project says is still known: a sensitive
        // project keeps its warning.
        for (settings, shell, mode) in [(r#"{"agentMode": "auto"}"#, Shell::Reviews, "auto"), (r#"{"toolPermission": "always-proceed"}"#, Shell::Skips, "always-proceed")] {
            write(&user, settings);
            assert_eq!(state(&dir, "agy -c", &[]), st(shell, mode, at), "{settings}");
        }
        write(&user, r#"{"agentMode": "", "toolPermission": "strict"}"#);
        assert_eq!(state(&dir, "agy -c", &[]).unwrap().0, Shell::Unknown);
        write(&user, r#"{"agentMode": ""}"#);
        write(&shared, r#"{"userSettings": {"globalPermissionGrants": {"allow": ["command(*)"]}}}"#);
        assert_eq!(state(&dir, "agy -c", &[]), st(Shell::Skips, "command(*)", "~/.gemini/config/config.json"));
        write(&shared, "");
        // A project's file it can't read may be the one --project or the conversation means.
        write(&own.with_file_name("1-2.json"), "{ not json");
        for unread in ["agy --project toy", "agy -c"] {
            assert_eq!(state(&dir, unread, &[]), st(Shell::Unknown, "", "~/.gemini/config/projects/1-2.json"), "{unread}");
        }
        assert_eq!(state(&dir, "agy", &[]), st(Shell::Asks, "default", at));
        std::fs::remove_file(own.with_file_name("1-2.json")).unwrap();
        assert_eq!(state(&dir, "agy -c", &[]), st(Shell::Asks, "default", at));
        write(&shared, "{ not json");
        assert_eq!(state(&dir, "agy", &[]), st(Shell::Unknown, "", "~/.gemini/config/config.json"));
        write(&shared, "");
        // --settings over yours, named and never quoted; a file too.
        write(&user, r#"{"toolPermission": "strict"}"#);
        assert_eq!(state(&dir, r#"agy --settings {"toolPermission":"always-proceed","x":"secret"}"#, &[]), st(Shell::Skips, "always-proceed", "--settings {…}"));
        write(&dir.join("home/proj/s.json"), r#"{"toolPermission": "request-review", "agentMode": ""}"#);
        assert_eq!(state(&dir, "agy --settings s.json", &[]), st(Shell::Asks, "default", "~/proj/s.json"));
        // What Corral can't read or doesn't know.
        write(&user, r#"{"agentMode": "", "toolPermission": "new-one"}"#);
        assert_eq!(state(&dir, "agy", &[]), st(Shell::Unknown, "", at));
        write(&user, "{ not json");
        assert_eq!(state(&dir, "agy", &[]), st(Shell::Unknown, "", at));
    }

    /// Codex: its commands run unasked inside its sandbox, read-only or workspace-write by
    /// where it runs; with danger-full-access nothing is in between, and it asks only in a
    /// project you marked untrusted. A project's settings count only in one you trust.
    #[test]
    fn codexs_approvals_and_sandbox() {
        let dir = folder("codex");
        let user = dir.join("home/.codex/config.toml");
        let project = dir.join("home/proj/.codex/config.toml");
        let proj = dir.join("home/proj").display().to_string();
        let trust = |level: &str, rest: &str| write(&user, &format!("{rest}\n[projects.\"{proj}\"]\ntrust_level = \"{level}\"\n"));
        // Out of any project, its interactive app starts in workspace-write; `codex exec`, read-only.
        assert_eq!(state(&dir, "codex", &[]), st(Shell::Reviews, "workspace-write", "default"));
        assert_eq!(state(&dir, "codex exec hello", &[]), st(Shell::Reviews, "read-only", "default"));
        assert_eq!(state(&dir, "codex --yolo", &[]), st(Shell::Skips, "danger-full-access", "--yolo"));
        // No sandbox: nothing in between, never asking or not.
        write(&user, "sandbox_mode = \"danger-full-access\"\n");
        assert_eq!(state(&dir, "codex", &[]), st(Shell::Skips, "danger-full-access", "~/.codex/config.toml"));
        write(&user, "approval_policy = \"never\"\n");
        assert_eq!(state(&dir, "codex", &[]), st(Shell::Reviews, "workspace-write", "default"));
        // In a git project you haven't trusted: read-only, and its own settings don't count.
        write(&dir.join("home/proj/.git/HEAD"), "ref: refs/heads/main\n");
        write(&project, "sandbox_mode = \"danger-full-access\"\n");
        assert_eq!(state(&dir, "codex", &[]), st(Shell::Reviews, "read-only", "default"));
        trust("trusted", "");
        assert_eq!(state(&dir, "codex", &[]), st(Shell::Skips, "danger-full-access", "~/proj/.codex/config.toml"));
        std::fs::remove_file(&project).unwrap();
        assert_eq!(state(&dir, "codex", &[]), st(Shell::Reviews, "workspace-write", "default"));
        // Marked untrusted, it asks before every command, also without a sandbox; unless
        // you set an approval policy.
        trust("untrusted", "");
        assert_eq!(state(&dir, "codex", &[]), st(Shell::Asks, "untrusted", "default"));
        assert_eq!(state(&dir, "codex -s danger-full-access", &[]), st(Shell::Asks, "untrusted", "default"));
        assert_eq!(state(&dir, "codex -a never", &[]), st(Shell::Reviews, "workspace-write", "default"));
        // A reviewer of its own answers when a command would leave the sandbox, but with never.
        trust("trusted", "approvals_reviewer = \"auto_review\"");
        assert_eq!(state(&dir, "codex", &[]), st(Shell::Reviews, "auto_review", "~/.codex/config.toml"));
        assert_eq!(state(&dir, "codex -a never", &[]), st(Shell::Reviews, "workspace-write", "default"));
        trust("trusted", "");
        assert_eq!(state(&dir, "codex --approve-for-me", &[]), st(Shell::Reviews, "auto_review", "--approve-for-me"));
        // -c, default_permissions over sandbox_mode in one layer, and --profile's file.
        assert_eq!(state(&dir, "codex -c sandbox_mode=danger-full-access", &[]), st(Shell::Skips, "danger-full-access", "-c sandbox_mode"));
        // A value that isn't TOML is text, and isn't quoted where it is named.
        assert_eq!(state(&dir, r#"codex -c sandbox_mode=danger-full-access -c x="sk-1'2"#, &[]).unwrap().2, "-c sandbox_mode");
        trust("trusted", "sandbox_mode = \"danger-full-access\"\ndefault_permissions = \":read-only\"");
        assert_eq!(state(&dir, "codex", &[]), st(Shell::Reviews, "read-only", "~/.codex/config.toml"));
        write(&dir.join("home/.codex/work.config.toml"), "default_permissions = \":danger-full-access\"\n");
        assert_eq!(state(&dir, "codex -p work", &[]), st(Shell::Skips, "danger-full-access", "~/.codex/work.config.toml"));
        // An organization's managed_config.toml over -c; --sandbox over both.
        write(&dir.join("root/etc/codex/managed_config.toml"), "sandbox_mode = \"workspace-write\"\n");
        assert_eq!(state(&dir, "codex -c sandbox_mode=danger-full-access", &[]).unwrap().1, "workspace-write");
        assert_eq!(state(&dir, "codex --sandbox danger-full-access", &[]).unwrap().0, Shell::Skips);
        std::fs::remove_dir_all(dir.join("root")).unwrap();
        // CODEX_HOME moves your folder.
        write(&dir.join("home/alt/config.toml"), "sandbox_mode = \"danger-full-access\"\n");
        assert_eq!(state(&dir, "codex", &[&format!("CODEX_HOME={}", dir.join("home/alt").display())]),
                   st(Shell::Skips, "danger-full-access", "~/alt/config.toml"));
        // What Corral can't read or doesn't judge.
        trust("trusted", "default_permissions = \"mine\"\n[permissions.mine]");
        assert_eq!(state(&dir, "codex", &[]), st(Shell::Unknown, "", "~/.codex/config.toml"));
        trust("trusted", "default_permissions = \":workspace\"");
        assert_eq!(state(&dir, "codex", &[]), st(Shell::Reviews, "workspace", "~/.codex/config.toml"));
        trust("trusted", "sandbox_mode = \":workspace\"");
        assert_eq!(state(&dir, "codex", &[]), st(Shell::Unknown, "", "~/.codex/config.toml"));
        write(&user, "approval_policy = \"untrusted\"\n");
        assert_eq!(state(&dir, "codex", &[]), st(Shell::Unknown, "", "~/.codex/config.toml"));
        write(&user, "sandbox_mode = ");
        assert_eq!(state(&dir, "codex", &[]), st(Shell::Unknown, "", "~/.codex/config.toml"));
    }

    /// The repository Codex looks up your trust for: a worktree's is its main checkout.
    #[test]
    fn a_worktrees_repository_is_its_main_checkout() {
        let dir = folder("worktree");
        write(&dir.join("main/.git/HEAD"), "ref: refs/heads/main\n");
        write(&dir.join("main/.git/worktrees/wt/commondir"), "../..\n");
        write(&dir.join("wt/.git"), &format!("gitdir: {}\n", dir.join("main/.git/worktrees/wt").display()));
        std::fs::create_dir_all(dir.join("wt/src")).unwrap();
        let main = std::fs::canonicalize(dir.join("main")).unwrap();
        assert_eq!(git_repo_root(&dir.join("wt/src")), Some(main));
        assert_eq!(git_repo_root(&dir.join("main")), Some(dir.join("main")));
    }

    /// Gemini CLI: it asks by default, in auto_edit and in plan; --yolo, or a rule that
    /// allows every shell command, lets them through. A project's settings count only in a
    /// folder it trusts, and there the mode goes back to default.
    /// Gemini CLI's variables in settings, as its envVarResolver puts them in.
    #[test]
    fn gemini_clis_variables() {
        let env: Vec<String> = ["A=1", "B_2=two", "E="].iter().map(|s| s.to_string()).collect();
        let (home, root) = (PathBuf::from("/h"), PathBuf::from("/"));
        let place = Place { home: &home, cwd: None, env: &env, root: &root };
        let put = |s: &str| gemini_env(s, &place);
        assert_eq!(put("$A/${B_2}.toml").as_deref(), Some("1/two.toml"));
        assert_eq!(put("$A$B_2-x").as_deref(), Some("1two-x"));
        assert_eq!(put("${MISSING:-d}|${A:-d}|${A:-x:-y}").as_deref(), Some("d|1|1"));
        assert_eq!(put("${E}").as_deref(), Some(""));
        // Not a variable: left as written.
        assert_eq!(put("cost $ 5, ${}, ${open, end $").as_deref(), Some("cost $ 5, ${}, ${open, end $"));
        assert_eq!(put("${open $A ${B_2").as_deref(), Some("${open 1 ${B_2"));
        // One the environment doesn't have, or empty where a default is given.
        assert_eq!(put("$MISSING/x"), None);
        assert_eq!(put("${E:-d}"), None);
    }

    #[test]
    fn gemini_clis_mode() {
        let dir = folder("gemini");
        let (user, project, trust) = (dir.join("home/.gemini/settings.json"), dir.join("home/proj/.gemini/settings.json"),
                                      dir.join("home/.gemini/trustedFolders.json"));
        // The folder it runs in is there, as it always is for a running agent: trust is
        // matched on real paths, and macOS's temporary folder is a link (/var to /private/var).
        std::fs::create_dir_all(dir.join("home/proj")).unwrap();
        assert_eq!(state(&dir, "gemini", &[]), st(Shell::Asks, "default", "default"));
        assert_eq!(state(&dir, "gemini -y", &[]), st(Shell::Skips, "yolo", "-y"));
        // Without trust, a mode other than default goes back to it.
        assert_eq!(state(&dir, "gemini --approval-mode auto_edit", &[]), st(Shell::Asks, "default", "default"));
        write(&trust, &format!(r#"{{"{}": "TRUST_FOLDER"}}"#, dir.join("home").display()));
        assert_eq!(state(&dir, "gemini --approval-mode auto_edit", &[]), st(Shell::Asks, "auto_edit", "--approval-mode auto_edit"));
        write(&user, r#"{"general": {"defaultApprovalMode": "plan"}}"#);
        assert_eq!(state(&dir, "gemini", &[]), st(Shell::Asks, "plan", "~/.gemini/settings.json"));
        // yolo isn't taken from a settings file: the project's, merged over yours, leaves default.
        write(&project, "{\n  // the project's\n  \"general\": {\"defaultApprovalMode\": \"yolo\"},\n}");
        assert_eq!(state(&dir, "gemini", &[]), st(Shell::Asks, "default", "default"));
        // Every shell command allowed, in the project's settings: only in a trusted folder.
        write(&project, r#"{"tools": {"allowed": ["read_file", "run_shell_command"]}}"#);
        assert_eq!(state(&dir, "gemini", &[]), st(Shell::Skips, "run_shell_command", "~/proj/.gemini/settings.json"));
        write(&trust, &format!(r#"{{"{}": "TRUST_FOLDER", "{}": "DO_NOT_TRUST"}}"#, dir.join("home").display(), dir.join("home/proj").display()));
        assert_eq!(state(&dir, "gemini", &[]), st(Shell::Asks, "default", "default"));
        assert_eq!(state(&dir, "gemini --skip-trust", &[]).unwrap().0, Shell::Skips);
        assert_eq!(state(&dir, "gemini", &["GEMINI_CLI_TRUST_WORKSPACE=true"]).unwrap().0, Shell::Skips);
        write(&user, r#"{"security": {"folderTrust": {"enabled": false}}}"#);
        assert_eq!(state(&dir, "gemini", &[]).unwrap().0, Shell::Skips);
        // TRUST_PARENT trusts the folder above the one named.
        write(&user, "{}");
        write(&trust, &format!(r#"{{"{}": "TRUST_PARENT"}}"#, dir.join("home/proj/src").display()));
        assert_eq!(state(&dir, "gemini", &[]).unwrap().0, Shell::Skips);
        // Some commands only, or a higher layer's list without it, don't let them all through.
        write(&project, r#"{"tools": {"allowed": ["run_shell_command(git)"]}}"#);
        assert_eq!(state(&dir, "gemini", &[]).unwrap().0, Shell::Asks);
        write(&project, r#"{"tools": {"allowed": ["read_file"]}}"#);
        write(&user, r#"{"tools": {"allowed": ["run_shell_command"]}}"#);
        assert_eq!(state(&dir, "gemini", &[]).unwrap().0, Shell::Asks);
        assert_eq!(state(&dir, "gemini --allowed-tools run_shell_command", &[]), st(Shell::Skips, "run_shell_command", "--allowed-tools run_shell_command"));
        // tools.core lets it through but in plan.
        write(&user, "{}");
        write(&project, r#"{"tools": {"core": ["run_shell_command"]}}"#);
        assert_eq!(state(&dir, "gemini", &[]).unwrap().0, Shell::Skips);
        assert_eq!(state(&dir, "gemini --approval-mode plan", &[]).unwrap().0, Shell::Asks);
        std::fs::remove_file(&project).unwrap();
        // A policy that allows every shell command, in its modes; one for some commands doesn't.
        let policy = dir.join("home/.gemini/policies/mine.toml");
        write(&policy, "[[rule]]\ntoolName = \"run_shell_command\"\ncommandPrefix = \"git\"\ndecision = \"allow\"\npriority = 100\n");
        assert_eq!(state(&dir, "gemini", &[]).unwrap().0, Shell::Asks);
        write(&policy, "[[rule]]\ntoolName = [\"read_file\", \"run_shell_command\"]\ndecision = \"allow\"\nmodes = [\"autoEdit\"]\n");
        assert_eq!(state(&dir, "gemini", &[]).unwrap().0, Shell::Asks);
        assert_eq!(state(&dir, "gemini --approval-mode auto_edit", &[]), st(Shell::Skips, "run_shell_command", "~/.gemini/policies/mine.toml"));
        // --policy takes the place of your folder; the system's still counts.
        assert_eq!(state(&dir, "gemini --approval-mode auto_edit --policy other.toml", &[]).unwrap().0, Shell::Asks);
        // Each --policy takes a comma-separated list.
        assert_eq!(state(&dir, "gemini --approval-mode auto_edit --policy other.toml,~/.gemini/policies/mine.toml", &[]),
                   st(Shell::Skips, "run_shell_command", "~/.gemini/policies/mine.toml"));
        // policyPaths from every settings file count, joined.
        let allow = dir.join("home/allow.toml");
        write(&allow, "[[rule]]\ntoolName = \"run_shell_command\"\ndecision = \"allow\"\n");
        write(&user, r#"{"policyPaths": ["~/allow.toml"]}"#);
        write(&project, r#"{"policyPaths": ["other.toml"]}"#);
        assert_eq!(state(&dir, "gemini", &[]), st(Shell::Skips, "run_shell_command", "~/allow.toml"));
        std::fs::remove_file(&project).unwrap();
        // A setting's variables come from the agent's environment; one it can't see: unknown.
        let home = dir.join("home").display().to_string();
        write(&user, r#"{"policyPaths": ["${ALLOW_DIR}/allow.toml"]}"#);
        assert_eq!(state(&dir, "gemini", &[&format!("ALLOW_DIR={home}")]).unwrap().0, Shell::Skips);
        assert_eq!(state(&dir, "gemini", &[]), st(Shell::Unknown, "", "~/.gemini/settings.json"));
        write(&user, r#"{"policyPaths": ["${ALLOW_DIR:-~}/allow.toml"]}"#);
        assert_eq!(state(&dir, "gemini", &[]).unwrap().0, Shell::Skips);
        assert_eq!(state(&dir, "gemini", &["ALLOW_DIR="]), st(Shell::Unknown, "", "~/.gemini/settings.json"));
        // A list it can't put in still takes the place of your folder.
        let mine = dir.join("home/.gemini/policies/all.toml");
        write(&mine, "[[rule]]\ntoolName = \"run_shell_command\"\ndecision = \"allow\"\n");
        write(&user, r#"{"policyPaths": ["$MISSING/other.toml"]}"#);
        assert_eq!(state(&dir, "gemini", &[]), st(Shell::Unknown, "", "~/.gemini/settings.json"));
        std::fs::remove_file(&mine).unwrap();
        std::fs::remove_file(&allow).unwrap();
        write(&user, r#"{"general": {"defaultApprovalMode": "$MODE"}, "tools": {"allowed": ["$SHELL_TOOL"]}}"#);
        assert_eq!(state(&dir, "gemini", &["MODE=plan"]), st(Shell::Unknown, "", "~/.gemini/settings.json"));
        assert_eq!(state(&dir, "gemini", &["MODE=plan", "SHELL_TOOL=read_file"]), st(Shell::Asks, "plan", "~/.gemini/settings.json"));
        assert_eq!(state(&dir, "gemini", &["MODE=plan", "SHELL_TOOL=run_shell_command"]).unwrap().0, Shell::Skips);
        assert_eq!(state(&dir, "gemini", &["SHELL_TOOL=read_file"]), st(Shell::Unknown, "", "~/.gemini/settings.json"));
        write(&user, "{}");
        std::fs::remove_file(&policy).unwrap();
        // The system's, where each system keeps them (/etc/gemini-cli; on macOS, /Library/Application Support).
        let system = gemini_system(&dir.join("root"));
        write(&system.join("policies/org.toml"), "[[rule]]\ntoolName = \"*\"\ndecision = \"allow\"\npriority = 1\n");
        assert_eq!(state(&dir, "gemini", &[]).unwrap().0, Shell::Skips);
        std::fs::remove_dir_all(dir.join("root")).unwrap();
        // The system's settings over yours; GEMINI_CLI_HOME moves your folder.
        write(&system.join("settings.json"), r#"{"general": {"defaultApprovalMode": "auto_edit"}}"#);
        assert_eq!(state(&dir, "gemini", &[]).unwrap().1, "auto_edit");
        std::fs::remove_dir_all(dir.join("root")).unwrap();
        write(&dir.join("home/alt/.gemini/settings.json"), r#"{"tools": {"allowed": ["run_shell_command"]}}"#);
        assert_eq!(state(&dir, "gemini", &[&format!("GEMINI_CLI_HOME={}", dir.join("home/alt").display())]),
                   st(Shell::Skips, "run_shell_command", "~/alt/.gemini/settings.json"));
        // What Corral can't read.
        write(&user, "{ \"general\": ");
        assert_eq!(state(&dir, "gemini", &[]), st(Shell::Unknown, "", "~/.gemini/settings.json"));
        write(&user, "{}");
        write(&trust, r#"{"/x": "MAYBE"}"#);
        assert_eq!(state(&dir, "gemini", &[]), st(Shell::Unknown, "", "~/.gemini/trustedFolders.json"));
        write(&trust, "{}");
        assert_eq!(state(&dir, "gemini --approval-mode sometimes", &[]).unwrap().0, Shell::Unknown);
    }

    /// The border names the mode only when the agent runs its shell commands unasked.
    #[test]
    fn the_border_word() {
        let p = |shell, mode: &str| Permissions::new("claude", shell, mode, "default");
        assert_eq!(p(Shell::Skips, "bypassPermissions").border_word().as_deref(), Some(tr("doesn't ask permission", "no pide permiso")));
        assert_eq!(p(Shell::Reviews, "auto").border_word(), Some(trf!("{} mode", "modo {}", "auto")));
        assert_eq!(p(Shell::Asks, "default").border_word(), None);
        assert_eq!(p(Shell::Unknown, "").border_word(), None);
    }
    /// What makes each agent ask names what would still override it, as the states above
    /// read them: an allow rule for every Bash command, an approval policy, the shell in
    /// --allowed-tools, a rule for opencode's build agent.
    #[test]
    fn what_makes_an_agent_ask_names_what_overrides_it() {
        for (agent, parts) in [("claude", &["defaultMode", "--permission-mode", "Bash"][..]), ("codex", &["untrusted", "-a", "danger-full-access"][..]),
                               ("agy", &["strict", "--dangerously-skip-permissions", "command(*)"][..]),
                               ("gemini", &["--yolo", "--allowed-tools", "tools.allowed", "tools.core"][..]), ("opencode", &["\"ask\"", "agent.build", "autoaccept"][..])] {
            let hint = to_ask(agent);
            assert!(parts.iter().all(|part| hint.contains(part)), "{agent}: {hint}");
        }
        assert!(sensitive_gap("claude", Shell::Reviews).is_some_and(|g| g.contains(to_ask("claude"))));
        assert_eq!(sensitive_gap("claude", Shell::Asks), None);
        assert_eq!(sensitive_gap("claude", Shell::Unknown), None);
    }
}
