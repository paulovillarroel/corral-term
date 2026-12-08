//! How an agent Corral knows treats the commands it runs in its own shell. Corral's
//! rules cover what an agent sends with `corral eval`; what it runs in its own shell goes
//! through the agent's own permissions. This module reads those from outside, to tell you
//! (the agent pane's border, `corral context`, `corral doctor`): it never changes them.
//!
//! Three states, and one for not knowing: the agent asks you before each shell command
//! (`asks`); runs them without asking you, past a reviewer of its own (`reviews`: Claude
//! Code's auto mode, where a classifier checks each one); or runs them with nothing in
//! between (`skips`: `--dangerously-skip-permissions`, `--yolo`, opencode's default).
//!
//! Claude Code and opencode are read in full: the command line, their settings files in
//! the order they read them, and their built-in default (auto mode in Claude Code 2.1.283
//! and later, allow in opencode). Codex and Gemini CLI only by the flags that turn their
//! checks off, `unknown` otherwise. What doesn't show from outside: a mode changed while
//! the agent runs (Claude Code's Shift+Tab, Gemini CLI's Ctrl+Y, opencode's settings), and
//! settings an organization serves from a server or through macOS's device management. A
//! Claude Code older than 2.1.283 may still start by asking; it reads as auto, the way
//! Corral errs here: toward fewer checks than there are, never more.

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
    } else if !from.is_empty() {
        trf!("it couldn't read {from}", "no pudo leer {from}")
    } else if agent == "codex" || agent == "gemini" {
        tr("of this agent it reads only the flags", "de este agente solo lee los flags").to_string()
    } else if AGENTS.iter().any(|(cmd, _)| *cmd == agent) {
        tr("it couldn't see what runs in the pane", "no pudo ver lo que corre en el panel").to_string()
    } else {
        tr("it doesn't know this agent", "no conoce este agente").to_string()
    }
}

/// Where a mode comes from, for people: the agent's default in words, the rest as written.
pub fn from_words(from: &str) -> String {
    if from == "default" { tr("its default", "su valor por defecto").to_string() } else { from.to_string() }
}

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
            _ => "allow",
        };
        return Some(Permissions::new(agent, Shell::Skips, mode, flag));
    }
    Some(match agent {
        "claude" => claude(&opts, place),
        "opencode" => opencode(&opts, place),
        _ => Permissions::new(agent, Shell::Unknown, "", ""),
    })
}

/// An option's value, `--name value`, `-n value` or `--name=value`, with the option as
/// written; the last one counts, as for the agents' own parsers.
fn value(opts: &[&str], long: &str, short: Option<&str>) -> Option<(String, String)> {
    let mut found = None;
    for (i, a) in opts.iter().enumerate() {
        if *a == long || Some(*a) == short {
            if let Some(v) = opts.get(i + 1) {
                found = Some((v.to_string(), format!("{a} {v}")));
            }
        } else if let Some(v) = a.strip_prefix(long).and_then(|r| r.strip_prefix('=')) {
            found = Some((v.to_string(), a.to_string()));
        }
    }
    found
}

/// The flags that turn an agent's checks off, as written, as the agents' own --help gives
/// them (Claude Code 2.1.339, Gemini CLI 0.42.0, opencode 1.18.32) and Codex's docs.
fn skip_flag(agent: &str, opts: &[&str]) -> Option<String> {
    let has = |flag: &str| opts.contains(&flag).then(|| flag.to_string());
    let set_to = |long: &str, short: Option<&str>, wanted: &str| value(opts, long, short).filter(|(v, _)| v == wanted).map(|(_, w)| w);
    match agent {
        "claude" => has("--dangerously-skip-permissions").or_else(|| set_to("--permission-mode", None, "bypassPermissions")),
        // Codex: both off at once, or its sandbox off with no approvals (either alone
        // still leaves the other).
        "codex" => has("--dangerously-bypass-approvals-and-sandbox").or_else(|| has("--yolo")).or_else(|| {
            let sandbox = set_to("--sandbox", Some("-s"), "danger-full-access")?;
            Some(format!("{sandbox} {}", set_to("--ask-for-approval", Some("-a"), "never")?))
        }),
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder for a test, empty.
    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("corral-perms-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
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
        // Codex and Gemini CLI are read by their flags only: without one, Corral can't tell.
        assert_eq!(state(&dir, "codex", &[]), st(Shell::Unknown, "", ""));
        assert_eq!(state(&dir, "gemini --approval-mode auto_edit", &[]), st(Shell::Unknown, "", ""));
        assert_eq!(state(&dir, "gemini --yolo", &[]), st(Shell::Skips, "yolo", "--yolo"));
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
}
