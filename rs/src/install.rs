//! `corral install` and `corral uninstall`. install.sh downloads Corral (or
//! uses a clone), makes sure this program is built, and runs `corral install`
//! from there. First it checks everything Corral needs and says what to do
//! about what is missing, offering to bring herdr and jsonlite itself;
//! only when nothing required is missing does it install. It never uses sudo
//! and only writes inside HOME. Every file of the
//! user's it edits (herdr's config, ~/.Rprofile, Fresh's config, and ~/.bashrc or
//! ~/.zshrc for the PATH) is backed up first, and `corral uninstall` takes out what
//! it added, except the PATH line.

use crate::env;
use crate::i18n::tr;
use crate::json::{self, Value};
use crate::setup::{self, PerSystem, ARK_VERSION, SYSTEM};
use crate::theme;
use crate::toml;
use crate::zip;
use std::io::IsTerminal;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const HERDR_MIN: (u32, u32, u32) = (0, 9, 5);
const CRAN: &str = "https://cloud.r-project.org";
const KEYS_BEGIN: &str = "# >>> Corral: shortcuts (corral uninstall removes them) >>>";
/// The marker earlier versions wrote; install and uninstall still recognize it.
const KEYS_BEGIN_OLD: &str = "# >>> Corral: atajos (corral desinstalar los quita) >>>";
const KEYS_END: &str = "# <<< Corral <<<";
const RPROFILE_MARK: &str = "# Corral";
/// herdr action ids that were renamed: bindings to the old ones are moved to the new ones.
const RENAMED_ACTIONS: [(&str, &str); 4] = [
    ("\"corral.atajos\"", "\"corral.keys\""),
    ("\"corral.layout-codigo\"", "\"corral.layout-code\""),
    ("\"corral.tema-dark-2026\"", "\"corral.theme-dark-2026\""),
    ("\"corral.tema-herdr\"", "\"corral.theme-herdr\""),
];

/// A single-file program the installer downloads when it is missing:
/// name, shown name, version, what for (English, Spanish), and for each system
/// (setup::SYSTEMS) the URL and the SHA-256 of that version's package. The hashes live
/// here, in Corral's own code (which the installer checks), so each download is checked
/// whether or not its project publishes a checksum; a new version needs its new hashes.
type Download = (&'static str, &'static str, &'static str, (&'static str, &'static str), PerSystem);

const DOWNLOADS: [Download; 3] = [
    ("fresh", "Fresh", "0.5.10", ("script editor", "editor de scripts"), [
        ("https://github.com/sinelaw/fresh/releases/download/v{v}/fresh-editor-x86_64-unknown-linux-musl.tar.gz",
         "06fb5399e0f9cf3e7591dd1610eb3edc2543d5adbdc383f5195de2658a438838"),
        ("https://github.com/sinelaw/fresh/releases/download/v{v}/fresh-editor-aarch64-apple-darwin.tar.xz",
         "d52c1a5b5792d38c4f7ec5c19422717f979671cfe3d5e053805815ed0a2a3141"),
        ("https://github.com/sinelaw/fresh/releases/download/v{v}/fresh-editor-x86_64-apple-darwin.tar.xz",
         "2b810a5be63c00e938193471703a27ace61d4c60060e3ca7dee0566fd5350be4"),
    ]),
    ("duckdb", "DuckDB", "2.0.1", ("View() tables", "tablas de View()"), [
        ("https://github.com/duckdb/duckdb/releases/download/v{v}/duckdb-cli-linux-amd64.tar.gz",
         "b676268be4d39e4e41a904442c9796c9914e645cc085c7505f048f2c992b5eca"),
        ("https://github.com/duckdb/duckdb/releases/download/v{v}/duckdb-cli-osx-arm64.tar.gz",
         "7809dc1ea9215db53f76bdd539e38186c2310b6a3b5800581bf65876048556aa"),
        ("https://github.com/duckdb/duckdb/releases/download/v{v}/duckdb-cli-osx-amd64.tar.gz",
         "f63131b6e1e69ded1a55e0b96f2f1d77658e4cf5b666346487c927820a4d53c5"),
    ]),
    ("air", "Air", "0.13.0", ("R code formatting", "formato del código de R"), [
        ("https://github.com/posit-dev/air/releases/download/{v}/air-x86_64-unknown-linux-gnu.tar.gz",
         "3909b12870df0b6a44e3f40376cd59aca373791c0abedd02dcbda7b136e4573c"),
        ("https://github.com/posit-dev/air/releases/download/{v}/air-aarch64-apple-darwin.tar.gz",
         "43a063302643c49c2e0eb98162a4a3e9388be1113252ff647e817378c251354f"),
        ("https://github.com/posit-dev/air/releases/download/{v}/air-x86_64-apple-darwin.tar.gz",
         "f49a1659147224000da9d87b9a13dafc49170b7f40c5b6a90d4d874827c4329f"),
    ]),
];

/// herdr, when it is missing: the version Corral was tested with, from
/// herdr's own GitHub release, checked against the SHA-256 written here like the
/// downloads above. It goes where herdr's own installer puts it (~/.local/bin/herdr),
/// as your herdr: `herdr update` keeps it current, and `corral uninstall` leaves it.
pub(crate) const HERDR: (&str, PerSystem) = ("0.9.5", [
    ("https://github.com/herdrdev/herdr/releases/download/v{v}/herdr-linux-x86_64",
     "14d9e8bc8b4a9e0118d77c32266f76d461f09b40342eb23752960bd89f59929d"),
    ("https://github.com/herdrdev/herdr/releases/download/v{v}/herdr-macos-aarch64",
     "fb77c2232a05a8035421382c894392f4174e4e38a18e48af3dd0290157c3a7e2"),
    ("https://github.com/herdrdev/herdr/releases/download/v{v}/herdr-macos-x86_64",
     "5fb0a908ec7f6745e3e245738b06bfad56c46391c391ab3c0955fbead01f1369"),
]);

/// uv, for the Python console, when it's missing (uv_step): a release
/// at least three days old, from uv's GitHub release (on Linux the static musl build,
/// which runs on any Linux), checked against the SHA-256 written here. uv and uvx go
/// where uv's own installer puts them (~/.local/bin), as your uv; uninstalling Corral
/// leaves them.
/// rig, Posit's R installation manager, which installs R when you have none: R's current
/// release, where Positron, VS Code and RStudio look for it (/opt/R on Linux, through the
/// system's package manager; CRAN's installer on macOS), with pak and Posit's package
/// repository set up. Its archive, unpacked into ~/.local as rig's install page says;
/// the SHA-256 of each, as rig's GitHub release lists them.
const RIG: (&str, PerSystem) = ("0.11.1", [
    ("https://github.com/r-lib/rig/releases/download/v{v}/rig-linux-x86_64-{v}.tar.gz",
     "757b5b7886b09a8a97f35ab6e71546b68044d323ffbcaa68adcbe818409af156"),
    ("https://github.com/r-lib/rig/releases/download/v{v}/rig-macos-arm64-{v}.tar.gz",
     "ee9b1eceaa99382e2b88a69e14ba4c178d14dcb5c64241bc58ef01d1750afe4b"),
    ("https://github.com/r-lib/rig/releases/download/v{v}/rig-macos-x86_64-{v}.tar.gz",
     "8434e9c11205c6606aa0a4fd619a2bb0dafb25c951ad2f3d9dea5f4fc48a579c"),
]);

pub(crate) const UV: (&str, PerSystem) = ("0.13.13", [
    ("https://github.com/astral-sh/uv/releases/download/{v}/uv-x86_64-unknown-linux-musl.tar.gz",
     "926d1122d4033fc7ff0d710d65430d98fdb2fad1fd527ee7fb78ad244910a271"),
    ("https://github.com/astral-sh/uv/releases/download/{v}/uv-aarch64-apple-darwin.tar.gz",
     "9e859ab62a9ad9a37ad8f33bb6982fd1529f1d6cd166355b77eb30fec703a5e5"),
    ("https://github.com/astral-sh/uv/releases/download/{v}/uv-x86_64-apple-darwin.tar.gz",
     "3d03adbdd9f943190a6cc21042396d084f5389a2f2fdeea947616ed8f39d90f5"),
]);

/// The R package Corral can't work without: jsonlite carries the variables (the
/// variables pane, `corral vars`, the plot index). httpgd, for plots, goes in too, but
/// Corral works without it, so it doesn't stop the install (r_httpgd).
const R_NEEDS: [&str; 1] = ["jsonlite"];

// ----------------------------------------------------------------------- places

fn xdg(var: &str, default: &str) -> PathBuf {
    std::env::var_os(var).filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| env::home().join(default))
}

fn data() -> PathBuf {
    xdg("XDG_DATA_HOME", ".local/share")
}

fn state() -> PathBuf {
    xdg("XDG_STATE_HOME", ".local/state")
}

fn bin() -> PathBuf {
    env::home().join(".local/bin")
}

fn dest() -> PathBuf {
    std::env::var_os("CORRAL_DIR").map(PathBuf::from).unwrap_or_else(|| data().join("corral-term"))
}

fn tools() -> PathBuf {
    data().join("corral/tools")
}

pub(crate) fn manifest() -> PathBuf {
    state().join("corral/install.json")
}

/// Whether this installation came from before balanced was the default, so that with no
/// `agents` setting it still asks for every request: its install record has a version but
/// not the `agents_default` mark, or is there but can't be read (it can't say). The update
/// also writes `agents: ask` (keep_approvals); this holds from the moment the new binary is
/// in, so an update cut short in between never runs balanced on such an installation.
pub(crate) fn from_before_balanced() -> bool {
    match std::fs::read_to_string(manifest()) {
        Err(e) => e.kind() != std::io::ErrorKind::NotFound,
        Ok(text) => match json::parse(&text) {
            Ok(m @ Value::Obj(_)) => m.get("version").str().is_some() && m.get("agents_default").is_null(),
            _ => true,
        },
    }
}

/// The install record's keys as Corral 0.1.7 and earlier named them, and their names now.
const OLD_KEYS: [(&str, &str); 10] = [
    ("carpeta", "folder"), ("en_el_lugar", "in_place"), ("fecha", "date"), ("respaldos", "backups"),
    ("herramientas", "tools"), ("herdr_creado", "herdr_created"), ("rprofile_creado", "rprofile_created"),
    ("fresh_creado", "fresh_created"), ("fresh_atajos_tuyos", "fresh_keys_user"), ("fresh_atajos_corral", "fresh_keys_corral"),
];

/// An install by Corral 0.1.7 or earlier: move its record (instalacion.json) and
/// its downloads (corral/herramientas) to their English names, and point the
/// links in ~/.local/bin at the new folder, so install and uninstall find them.
fn migrate_old_install() {
    let old = state().join("corral/instalacion.json");
    if old.exists() && !manifest().exists() {
        let mut done = Value::obj();
        if let Value::Obj(fields) = env::read_json(&old) {
            for (k, v) in fields {
                done.set(OLD_KEYS.iter().find(|(o, _)| *o == k).map_or(k.as_str(), |(_, n)| n), v);
            }
        }
        env::write_json(&manifest(), &done);
        if manifest().exists() {
            let _ = std::fs::remove_file(&old);
        }
    }
    let old = data().join("corral/herramientas");
    if !old.is_dir() || tools().exists() || std::fs::rename(&old, tools()).is_err() {
        return;
    }
    for (name, ..) in DOWNLOADS {
        let at = bin().join(name);
        let Ok(target) = std::fs::read_link(&at) else { continue };
        if let Ok(rest) = target.strip_prefix(&old) {
            let _ = link(&tools().join(rest), &at);
        }
    }
}

fn rprofile() -> PathBuf {
    std::env::var_os("R_PROFILE_USER").map(PathBuf::from).unwrap_or_else(|| env::home().join(".Rprofile"))
}

fn fresh_dir() -> PathBuf {
    theme::config_home().join("fresh")
}

pub(crate) fn claude_dir() -> PathBuf {
    std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from).unwrap_or_else(|| env::home().join(".claude"))
}

/// Corral's skill, by the name agents see. Until 0.1.18 it was corral-r, from when
/// Corral was R only; the installer takes the old links away (old_skill_links).
const SKILL: &str = "corral";
const OLD_SKILL: &str = "corral-r";

/// Where Corral's skill goes. It follows the open Agent Skills standard
/// (agentskills.io): ~/.agents/skills is the shared place (Codex, Antigravity, opencode
/// and others read it), and Claude Code and Gemini CLI read their own folders.
fn skill_places() -> Vec<(PathBuf, &'static str)> {
    let mut places = vec![(env::home().join(".agents/skills").join(SKILL),
                           tr("~/.agents/skills (Codex, Antigravity, opencode and other agents)", "~/.agents/skills (Codex, Antigravity, opencode y otros agentes)"))];
    if which("claude").is_some() || claude_dir().is_dir() {
        places.push((claude_dir().join("skills").join(SKILL), "~/.claude/skills (Claude Code)"));
    }
    if gemini_here() {
        places.push((gemini_dir().join("skills").join(SKILL), "~/.gemini/skills (Gemini CLI)"));
    }
    places
}

fn gemini_dir() -> PathBuf {
    env::home().join(".gemini")
}

/// Whether Gemini CLI is here: installed, or with settings of its own. Its folder alone
/// doesn't say so, since Antigravity keeps its own things there too.
fn gemini_here() -> bool {
    which("gemini").is_some() || gemini_dir().join("settings.json").exists()
}

fn codex_dir() -> PathBuf {
    std::env::var_os("CODEX_HOME").filter(|d| !d.is_empty()).map(PathBuf::from).unwrap_or_else(|| env::home().join(".codex"))
}

/// Where Corral's start hook goes (`corral context --agent-start`, SessionStart): the
/// files the agents installed (or whose folder is there) read their hooks from. opencode
/// has no hook at the start of a session: a plugin does it there (opencode_plugin).
fn hook_places() -> Vec<(PathBuf, &'static str)> {
    let mut places = Vec::new();
    if which("claude").is_some() || claude_dir().is_dir() {
        places.push((claude_dir().join("settings.json"), "Claude Code"));
    }
    if which("codex").is_some() || codex_dir().is_dir() {
        places.push((codex_dir().join("hooks.json"), "Codex"));
    }
    if which("agy").is_some() || gemini_dir().join("antigravity-cli").is_dir() {
        places.push((gemini_dir().join("config/hooks.json"), ANTIGRAVITY));
    }
    if gemini_here() {
        places.push((gemini_dir().join("settings.json"), "Gemini CLI"));
    }
    places
}

/// The agent whose hooks file has a shape of its own: a name for each hook, and under it
/// its events (with_agy_hooks).
const ANTIGRAVITY: &str = "Antigravity";

fn opencode_dir() -> PathBuf {
    theme::config_home().join("opencode")
}

/// Where Corral's opencode plugin is linked, when opencode or its folder is there: one
/// of the plugins opencode loads by itself, from its own folder in Corral's copy.
fn opencode_plugin() -> Option<PathBuf> {
    (which("opencode").is_some() || opencode_dir().is_dir()).then(|| opencode_dir().join("plugins/corral.js"))
}

// ----------------------------------------------------------------------- output

struct Style {
    green: &'static str,
    red: &'static str,
    yellow: &'static str,
    cyan: &'static str,
    bold: &'static str,
    dim: &'static str,
    off: &'static str,
}

fn style() -> Style {
    if std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none() {
        Style { green: "\x1b[32m", red: "\x1b[31m", yellow: "\x1b[33m", cyan: "\x1b[36m", bold: "\x1b[1m", dim: "\x1b[2m", off: "\x1b[0m" }
    } else {
        Style { green: "", red: "", yellow: "", cyan: "", bold: "", dim: "", off: "" }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum State {
    Ok,
    Missing,
    Warn,
    Download,
}

fn mark(s: &Style, state: State) -> String {
    let (m, c) = match state {
        State::Ok => ("✓", s.green),
        State::Missing => ("✗", s.red),
        State::Warn => ("!", s.yellow),
        State::Download => ("↓", s.cyan),
    };
    format!("{c}{m}{}", s.off)
}

fn step(text: &str, state: State) {
    println!("  {} {text}", mark(&style(), state));
}

fn short(p: &Path) -> String {
    match p.strip_prefix(env::home()) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".into(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => p.display().to_string(),
    }
}

// ----------------------------------------------------------------------- small helpers

/// Quarto in the checklist: Corral uses yours for the preview and the render of documents
/// and doesn't install it, so without it the checklist says so and where to read how;
/// a document's chunks still run in the consoles. `found`: what the one on the PATH, as
/// the preview finds it, says to `--version` (empty when it doesn't run or doesn't say),
/// None when there is none. Quarto always says its version, so one that doesn't won't
/// run a preview either.
fn quarto_check(found: Option<String>) -> Check {
    match found {
        Some(v) if !v.is_empty() => check("optional", State::Ok, "Quarto", trf!("{v}, documents' preview and render (corral preview, corral render)",
                                                                                "{v}, vista previa y render de documentos (corral preview, corral render)"), &[]),
        Some(_) => check("optional", State::Warn, "Quarto",
                         tr("there is a quarto on the PATH, but it doesn't run: no preview or render",
                            "hay un quarto en el PATH, pero no corre: no hay vista previa ni render"),
                         &[tr("quarto --version doesn't answer; to install it again:", "quarto --version no responde; para instalarlo de nuevo:"),
                           "  https://corral-term.dev/docs/quarto.html#install"]),
        None => check("optional", State::Warn, "Quarto",
                      tr("without Quarto, a document's chunks run in the consoles, but it has no preview or render",
                         "sin Quarto, los chunks de un documento corren en las consolas, pero no hay vista previa ni render"),
                      &[tr("Corral uses Quarto but doesn't install it; how to install it:", "Corral usa Quarto pero no lo instala; cómo instalarlo:"),
                        "  https://corral-term.dev/docs/quarto.html#install"]),
    }
}

/// What Quarto says to --version, only when it ran and succeeded: one that fails can
/// still print a dotted number, as with a missing GLIBC_2.34 on an older Linux. Its first
/// word as it says it, build metadata included (1.11.9+local, from a packager).
fn quarto_version(q: &Path) -> String {
    match output(Command::new(q).arg("--version")) {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).split_whitespace().next()
            .filter(|v| v.starts_with(|c: char| c.is_ascii_digit()) && v.contains('.'))
            .unwrap_or("").to_string(),
        _ => String::new(),
    }
}

fn which(name: &str) -> Option<PathBuf> {
    env::which(name).or_else(|| Some(bin().join(name)).filter(|p| p.is_file()))
}

/// Run `cmd` and collect what it prints. A program written a moment ago can't start while
/// another process still has it open for writing ("Text file busy"): a thread of this
/// process forked as it was being written, and the child hasn't closed its copy yet. That
/// passes within milliseconds, so it is tried again, for up to about 0.6 s; without
/// this, a download checked right after it is written could look broken and be dropped.
fn output(cmd: &mut Command) -> std::io::Result<std::process::Output> {
    let mut wait = 5;
    loop {
        match cmd.output() {
            Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy && wait <= 320 => {
                std::thread::sleep(std::time::Duration::from_millis(wait));
                wait *= 2;
            }
            done => return done,
        }
    }
}

pub(crate) fn version_of(program: &Path, arg: &str) -> String {
    let Ok(out) = output(Command::new(program).arg(arg)) else { return String::new() };
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    text.split(|c: char| !(c.is_ascii_digit() || c == '.')).find(|w| w.contains('.') && w.chars().next().is_some_and(|c| c.is_ascii_digit()))
        .map(|w| w.trim_matches('.').to_string()).unwrap_or_default()
}

fn as_tuple(v: &str) -> (u32, u32, u32) {
    let mut it = v.split('.').map(|x| x.parse().unwrap_or(0));
    (it.next().unwrap_or(0), it.next().unwrap_or(0), it.next().unwrap_or(0))
}

fn is_wsl() -> bool {
    std::fs::read_to_string("/proc/sys/kernel/osrelease").map(|s| s.to_lowercase().contains("microsoft")).unwrap_or(false)
}

fn is_corral_dir(d: &Path) -> bool {
    d.join("rs/Cargo.toml").is_file() && d.join("herdr/herdr-plugin.toml").is_file()
}

pub(crate) fn backup(path: &Path, done: &mut Vec<String>) -> bool {
    if path.exists() {
        let copy = path.with_file_name(format!("{}.before-corral-{}", path.file_name().map(|n| n.to_string_lossy()).unwrap_or_default(), env::stamp()));
        if std::fs::copy(path, &copy).is_err() {
            return false;
        }
        done.push(copy.to_string_lossy().into_owned());
    }
    true
}

/// A symlink at `at` pointing to `target`, replacing an older symlink or file.
fn link(target: &Path, at: &Path) -> Result<(), String> {
    if let Some(d) = at.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    // Made next to it, then renamed over it in one step: if the new link can't be made,
    // the old one still works.
    let name = at.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let new = at.with_file_name(format!(".{name}.corral-new"));
    let _ = std::fs::remove_file(&new);
    symlink(target, &new).map_err(|e| format!("{}: {e}", at.display()))?;
    std::fs::rename(&new, at).map_err(|e| {
        let _ = std::fs::remove_file(&new);
        format!("{}: {e}", at.display())
    })
}

fn points_into(p: &Path, folder: &Path) -> bool {
    p.is_symlink() && match (std::fs::canonicalize(p), std::fs::canonicalize(folder)) {
        (Ok(a), Ok(b)) => a.starts_with(b),
        _ => false,
    }
}

/// Whether your R has pak: the installer then installs R packages with it, as you
/// would. The checklist's probe sets it (checks); otherwise R is asked once.
static HAS_PAK: std::sync::Mutex<Option<bool>> = std::sync::Mutex::new(None);

fn set_has_pak(v: bool) {
    *HAS_PAK.lock().unwrap_or_else(|e| e.into_inner()) = Some(v);
}

fn has_pak() -> bool {
    if let Some(v) = *HAS_PAK.lock().unwrap_or_else(|e| e.into_inner()) {
        return v;
    }
    // Not remembered without R: rig may install it later in this run, pak with it.
    let Some(r) = crate::versions::rscript().or_else(|| which("Rscript")) else { return false };
    let v = setup::r_packages(&r, &["pak"])[0];
    set_has_pak(v);
    v
}

/// The command to install these R packages yourself: pak's if your R has it, else
/// install.packages; from the repositories the installer takes them from when they are
/// yours (hint_repos), else from CRAN.
fn install_r(pkgs: &[&str]) -> String {
    let named = std::env::var("CORRAL_R_REPOS").unwrap_or_default();
    install_r_with(pkgs, has_pak(), &hint_repos(&named, R_KEEPS_OWN_REPOS.load(std::sync::atomic::Ordering::Relaxed)))
}

/// Where a command to install R packages yourself takes them from, as r_repos_code picks:
/// the repositories you named in CORRAL_R_REPOS, those R keeps of its own (an
/// institution's mirror, where CRAN may be blocked), or CRAN.
#[derive(Debug, PartialEq)]
enum HintRepos {
    Cran,
    /// R's own, read as the installer read them (run_r, r_probe): without your .Rprofile,
    /// which could set others, and without "@CRAN@", which r_repos_code leaves out too:
    /// install.packages stops on it without a terminal.
    Rs,
    /// CORRAL_R_REPOS, read from the variable as r_repos_code reads it, never written
    /// out: a URL can carry a token (in its password, its query, or its path, where it
    /// can't be told from a folder), and the checklist's output gets read and shared.
    Named,
}

/// R code for the repositories in CORRAL_R_REPOS, split as r_repos_code splits them.
const NAMED_REPOS: &str = r#"strsplit(trimws(Sys.getenv("CORRAL_R_REPOS")), "[[:space:],]+")[[1]]"#;

fn hint_repos(named: &str, r_own_repos: bool) -> HintRepos {
    if named.chars().any(|c| !c.is_whitespace() && c != ',') {
        HintRepos::Named
    } else if r_own_repos {
        HintRepos::Rs
    } else {
        HintRepos::Cran
    }
}

fn install_r_with(pkgs: &[&str], pak: bool, repos: &HintRepos) -> String {
    let list = pkgs.iter().map(|p| format!("\"{p}\"")).collect::<Vec<_>>().join(", ");
    match (pak, repos) {
        // pak takes R's repositories (and CRAN, as it always adds).
        (true, HintRepos::Cran) => format!("Rscript -e 'pak::pak(c({list}))'"), // net: text
        (true, HintRepos::Rs) => format!("Rscript --no-init-file -e 'pak::pak(c({list}))'"), // net: text
        (true, HintRepos::Named) => format!("Rscript -e 'options(repos = {NAMED_REPOS}); pak::pak(c({list}))'"), // net: text
        (false, HintRepos::Cran) => format!("Rscript -e 'install.packages(c({list}), repos = \"{CRAN}\")'"), // net: text
        (false, HintRepos::Rs) => format!("Rscript --no-init-file -e 'install.packages(c({list}), repos = setdiff(getOption(\"repos\"), \"@CRAN@\"))'"), // net: text
        (false, HintRepos::Named) => format!("Rscript -e 'install.packages(c({list}), repos = {NAMED_REPOS})'"), // net: text
    }
}

/// "a", "a and b", "a, b and c", in the user's language.
fn and_list(items: &[&str]) -> String {
    match items.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{}{}{last}", rest.join(", "), tr(" and ", " y ")),
        _ => items.join(""),
    }
}

fn on_path(dir: &Path) -> bool {
    std::env::var_os("PATH").map(|p| std::env::split_paths(&p).any(|d| d == dir)).unwrap_or(false)
}

// ----------------------------------------------------------------------- checks

struct Check {
    group: &'static str, // required | installer | optional
    /// A required check's name for the stop ping (herdr, r…), the same in any language.
    id: &'static str,
    state: State,
    name: String,
    detail: String,
    fix: Vec<String>, // what to do, line by line; a line starting with two spaces is a command
    /// What is missing that the installer can bring itself (bring):
    /// a short name, and what it would do.
    brings: Option<(String, String)>,
}

fn check(group: &'static str, state: State, name: &str, detail: impl Into<String>, fix: &[&str]) -> Check {
    Check { group, id: "", state, name: name.into(), detail: detail.into(), fix: fix.iter().map(|s| s.to_string()).collect(), brings: None }
}

impl Check {
    fn id(mut self, id: &'static str) -> Check {
        self.id = id;
        self
    }

    fn brings(mut self, short: impl Into<String>, what: impl Into<String>) -> Check {
        self.brings = Some((short.into(), what.into()));
        self
    }
}

/// How to install R here when the installer can't ask (no terminal, and sudo wants a
/// password), line by line (a line starting with two spaces is a command): corral install
/// in a terminal, which offers it, or rig by hand, as its install page says.
fn r_install_steps() -> Vec<String> {
    let url = RIG.1[SYSTEM].0.replace("{v}", RIG.0);
    vec![tr("In a terminal, corral install offers to install R with rig, Posit's R installation manager (your password, once):",
            "En una terminal, corral install ofrece instalar R con rig, el instalador de R de Posit (tu contraseña, una vez):").into(),
         "  corral install".into(),
         tr("Or with rig yourself, then corral install:", "O con rig tú mismo, y después corral install:").into(),
         format!("  curl -Ls {url} | tar xz -C ~/.local"), // net: text
         "  ~/.local/bin/rig add release".into()]
}

/// On macOS, how to make Option work as Alt in the terminal the installer runs in, where
/// that terminal needs it (WezTerm already sends Alt): Alt+Enter in the console, Alt+- in
/// the editor. None elsewhere.
fn option_as_alt(term_program: Option<&str>, kitty: bool) -> Option<String> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    Some(match (term_program.unwrap_or(""), kitty) {
        (_, true) => tr("add macos_option_as_alt yes to kitty.conf", "agrega macos_option_as_alt yes a kitty.conf").into(),
        ("Apple_Terminal", _) => tr("Terminal → Settings → Profiles → Keyboard → Use Option as Meta key",
                                    "Terminal → Ajustes → Perfiles → Teclado → Usar Opción como tecla Meta").into(),
        ("iTerm.app", _) => tr("iTerm2 → Settings → Profiles → Keys → Left Option key: Esc+",
                               "iTerm2 → Ajustes → Profiles → Keys → Left Option key: Esc+").into(),
        ("ghostty", _) => tr("add macos-option-as-alt = true to Ghostty's config", "agrega macos-option-as-alt = true a la configuración de Ghostty").into(),
        ("WezTerm", _) => return None,
        _ => tr("turn on \"Option as Meta (or Alt)\" in your terminal's settings", "activa \"Option como Meta (o Alt)\" en los ajustes de tu terminal").into(),
    })
}

fn checks(in_place: bool, src: &Path) -> Vec<Check> {
    let mut out = Vec::new();
    let target = if in_place { src.to_path_buf() } else { dest() };

    // Required -------------------------------------------------------------
    out.push(check("required", State::Ok, tr("System", "Sistema"), format!("{}{}", setup::SYSTEMS[SYSTEM], if is_wsl() { " (WSL)" } else { "" }), &[]));
    match which("herdr") {
        None => out.push(check("required", State::Missing, "herdr", tr("not installed", "no está instalado"),
                               &[tr("Install herdr, the terminal Corral lives in:", "Instala herdr, la terminal donde vive Corral:"),
                                 "  curl -fsSL https://herdr.dev/install.sh | sh"]).id("herdr")
                     .brings("herdr", trf!("herdr {}, the terminal Corral lives in: from herdr's GitHub release, SHA-256 checked, into {}",
                                           "herdr {}, la terminal donde vive Corral: desde la versión publicada en GitHub, con su SHA-256 comprobado, en {}",
                                           HERDR.0, short(&bin())))),
        Some(h) => {
            let v = version_of(&h, "--version");
            let ok = !v.is_empty() && as_tuple(&v) >= HERDR_MIN;
            let update = [tr("Corral needs herdr 0.9.5 or newer. Update it:", "Corral necesita herdr 0.9.5 o más nuevo. Actualízalo:"), "  herdr update"];
            let shown = if v.is_empty() { tr("unknown version", "versión desconocida").to_string() } else { v.clone() };
            let row = check("required", if ok { State::Ok } else { State::Missing }, "herdr", shown.clone(), if ok { &[] } else { &update }).id("herdr_old");
            out.push(if !ok {
                // Too old: herdr's own updater brings the latest (bring).
                row.brings("herdr", trf!("herdr update, from {shown} to its latest version: herdr's own updater, which checks what it downloads",
                                         "herdr update, de {shown} a su última versión: el actualizador del propio herdr, que comprueba lo que descarga"))
            } else if as_tuple(&v) < as_tuple(HERDR.0) {
                // Works, but older than the version Corral was tested with: update_yours offers it.
                let fix = trf!("herdr {v} is older than the {} Corral was tested with; herdr updates itself:", "herdr {v} es más viejo que el {} que probó Corral; herdr se actualiza solo:", HERDR.0);
                check("required", State::Warn, "herdr", trf!("{v} (Corral was tested with {})", "{v} (Corral probó el {})", HERDR.0), &[&fix, "  herdr update"]).id("herdr_old")
            } else {
                row
            });
        }
    }
    match crate::versions::rscript().or_else(|| which("Rscript")) {
        // R is optional, as Python and SQL are: without it Corral works in Python and SQL,
        // and starts there; installing R later and running corral install adds it.
        // With a terminal, corral install offers it (r_question); without one, it installs
        // it where sudo needs no password, and otherwise says how.
        None if can_ask() && rig_without_sudo() => out.push(check("optional", State::Download, "R",
            tr("not installed: will offer to install it with your rig, in your home folder (its user mode, no password)",
               "no está instalado: ofrezco instalarlo con tu rig, en tu carpeta personal (su modo usuario, sin contraseña)"), &[])),
        None if can_ask() => out.push(check("optional", State::Download, "R",
            tr("not installed: will offer to install it with rig, Posit's R installation manager (your password, once)",
               "no está instalado: ofrezco instalarlo con rig, el instalador de R de Posit (tu contraseña, una vez)"), &[])),
        None if unattended_sudo() || (!asks() && rig_without_sudo()) => out.push(check("optional", State::Download, "R",
            tr("not installed: will install it with rig, Posit's R installation manager (no password needed here)",
               "no está instalado: lo instalo con rig, el instalador de R de Posit (aquí no hace falta contraseña)"), &[])),
        None => {
            let fix = r_install_steps();
            let fix: Vec<&str> = fix.iter().map(String::as_str).collect();
            out.push(check("optional", State::Warn, "R", tr("not installed: Corral works in Python and SQL, and R whenever you add it",
                                                          "no está instalado: Corral funciona en Python y SQL, y en R cuando lo agregues"), &fix));
        }
        Some(r) => {
            out.push(check("required", State::Ok, "R", version_of(&r, "--version"), &[]));
            let pkgs = ["httpgd", "jsonlite", "nanoparquet", "arrow", "rlang", "duckdb", "DBI", "pak"];
            let vers = r_probe(&r, &pkgs);
            let has: Vec<bool> = vers.iter().map(|v| v.is_some()).collect();
            // "2.1.4, you already have it": each package that is there, with its version.
            let have = |i: usize| vers[i].as_deref().map(|v| format!("{v}, ")).unwrap_or_default();
            set_has_pak(has[7]);
            let missing: Vec<&str> = R_NEEDS.into_iter().filter(|p| !has[pkgs.iter().position(|x| x == p).unwrap_or(0)]).collect();
            if missing.is_empty() {
                out.push(check("required", State::Ok, tr("R packages", "Paquetes de R"), format!("jsonlite {}", vers[1].as_deref().unwrap_or("")).trim_end(), &[]));
            } else {
                let cmd = format!("  {}", install_r(&missing));
                let (list, names) = (missing.join(", "), and_list(&missing));
                out.push(check("required", State::Missing, tr("R packages", "Paquetes de R"), trf!("missing {list}", "falta {list}"),
                               &[tr("Install jsonlite, which carries the variables to Corral:",
                                    "Instala jsonlite, que lleva las variables a Corral:"), &cmd]).id("r_packages")
                         .brings(names.clone(), if has[7] {
                             trf!("{names}, the R package that carries the variables: with pak, into your R library, without sudo",
                                  "{names}, el paquete de R que lleva las variables: con pak, en tu biblioteca de R, sin sudo")
                         } else {
                             trf!("{names}, the R package that carries the variables: into your R library, without sudo",
                                  "{names}, el paquete de R que lleva las variables: en tu biblioteca de R, sin sudo")
                         }));
            }
            // httpgd draws R's plots for Mirador and the agent. Corral works without it
            // (no plots there), so it doesn't stop the install: the installer puts it in
            // your R library, and if it can't, it says how (r_httpgd).
            if has[0] {
                out.push(check("installer", State::Ok, "httpgd", format!("{}{}", have(0), tr("you already have it (R's plots)", "ya lo tienes (los gráficos de R)")), &[]));
            } else {
                out.push(check("installer", State::Download, "httpgd",
                               tr("will install it in your R library (R's plots, in Mirador and for the agent)",
                                  "lo instalo en tu biblioteca de R (los gráficos de R, en Mirador y para el agente)"), &[]));
            }
            // nanoparquet even with arrow there: View() with arrow is slower, and in a
            // long session R's memory keeps growing with each table (bench/repeat.R).
            // The installer puts it in your R library when it's missing.
            if has[2] {
                out.push(check("installer", State::Ok, "nanoparquet", format!("{}{}", have(2), tr("you already have it (View()'s tables)", "ya lo tienes (las tablas de View())")), &[]));
            } else {
                out.push(check("installer", State::Download, "nanoparquet",
                               tr("will install it in your R library (big tables open faster in View(), R's memory stays steady)",
                                  "lo instalo en tu biblioteca de R (las tablas grandes abren más rápido en View() y la memoria de R se mantiene estable)"), &[]));
            }
            // SQL in R (corral_sql) runs on duckdb. Posit's package manager has it
            // compiled for the systems it builds for (seconds); compiling it takes a
            // long while, so elsewhere, and from repositories of yours or of R's own
            // (r_binaries), it is optional.
            if has[5] && has[6] {
                out.push(check("installer", State::Ok, "duckdb", format!("{}{}", have(5), tr("you already have it (SQL in R)", "ya lo tienes (SQL en R)")), &[]));
            } else if r_binaries() {
                out.push(check("installer", State::Download, "duckdb",
                               tr("will install it in your R library, already compiled (SQL in R)",
                                  "lo instalo en tu biblioteca de R, ya compilado (SQL en R)"), &[]));
            } else {
                let cmd = format!("  {}", install_r(&["duckdb", "DBI"]));
                out.push(check("optional", State::Warn, "duckdb", tr("not installed (SQL in R)", "no está instalado (SQL en R)"),
                               &[tr("SQL in R runs on duckdb; here it may have to compile, which takes a while:",
                                    "SQL en R corre sobre duckdb; aquí puede que haya que compilarlo, y tarda un rato:"), &cmd]));
            }
            if !has[4] {
                let cmd = format!("  {}", install_r(&["rlang"]));
                out.push(check("optional", State::Warn, tr("More R packages", "Más paquetes de R"), tr("missing rlang", "falta rlang"),
                               &[tr("rlang avoids redrawing a plot, and lets checkpoints see objects changed in place:",
                                    "rlang evita volver a dibujar un gráfico, y permite que los respaldos vean objetos cambiados en el lugar:"), &cmd]));
            }
        }
    }
    let target_used = std::fs::read_dir(&target).map(|mut d| d.next().is_some()).unwrap_or(false);
    if !in_place && target_used && !is_corral_dir(&target) {
        out.push(check("required", State::Missing, tr("Folder", "Carpeta"),
                       trf!("{} already exists and isn't Corral's", "{} ya existe y no es de Corral", short(&target)),
                       &[tr("Move it, or pick another folder with CORRAL_DIR=/other/folder before installing.",
                            "Muévela, o elige otra carpeta con CORRAL_DIR=/otra/carpeta antes de instalar.")]).id("folder"));
    }

    // What the installer brings -------------------------------------------------
    out.push(check("installer", State::Ok, "corral", trf!("{VERSION}, built", "{VERSION}, compilado"), &[]));
    for (name, shown, v, what, ..) in DOWNLOADS {
        // Corral runs its own copy, at the version it was tested with (env::corral_tool),
        // whatever else you have: yours stays yours, and Corral doesn't run it.
        let yours = env::which_yours(name).map(|p| {
            let found = version_of(&p, "--version");
            if found.is_empty() { short(&p) } else { found }
        });
        let also = yours.map(|y| trf!("; yours ({y}) stays yours", "; el tuyo ({y}) sigue siendo tuyo")).unwrap_or_default();
        // There and answering, as corral_copy decides.
        let exe = tools().join(format!("{name}-{v}")).join(name);
        let here = exe.is_file() && !version_of(&exe, "--version").is_empty();
        match corral_tool_version(name) {
            _ if here => out.push(check("installer", State::Ok, shown, trf!("{v}, Corral's copy{also}", "{v}, la copia de Corral{also}"), &[])),
            Some(own) => out.push(check("installer", State::Download, shown,
                                        trf!("will update Corral's copy, {own} → {v}{also}", "actualizo la copia de Corral, {own} → {v}{also}"), &[])),
            None => {
                let what = tr(what.0, what.1);
                out.push(check("installer", State::Download, shown,
                               trf!("will download {v} ({what}), Corral's own copy{also}", "descargo {v} ({what}), la copia de Corral{also}"), &[]));
            }
        }
    }
    if data().join("corral/ark").join(ARK_VERSION).join("ark").is_file() {
        out.push(check("installer", State::Ok, "Ark", trf!("{ARK_VERSION}, you already have it", "{ARK_VERSION}, ya lo tienes"), &[]));
    } else {
        out.push(check("installer", State::Download, "Ark",
                       trf!("will download {ARK_VERSION} (Positron's R console)", "descargo {ARK_VERSION} (la consola de R de Positron)"), &[]));
    }

    // Optional -------------------------------------------------------------
    match which("uv") {
        Some(uv) => {
            let have = version_of(&uv, "--version");
            let older = !have.is_empty() && as_tuple(&have) < as_tuple(UV.0);
            if older && uv_from(&uv) == UvFrom::Corral {
                out.push(check("installer", State::Download, "uv", trf!("will update Corral's copy, {have} → {}", "actualizo la copia de Corral, {have} → {}", UV.0), &[]));
            } else if older && uv_from(&uv) == UvFrom::Placed {
                // A plain uv in ~/.local/bin that uv's installer didn't put there: uv self
                // update can't update it, so Corral offers the tested one in its place.
                let fix = trf!("uv {have} in {} didn't come from uv's installer, so uv self update can't update it; with a terminal, corral install offers to put {} in its place.",
                               "uv {have} en {} no vino del instalador de uv, así que uv self update no puede actualizarlo; en una terminal, corral install ofrece poner el {} en su lugar.",
                               short(&bin()), UV.0);
                out.push(check("optional", State::Warn, "uv", trf!("{have}, yours (Corral was tested with {})", "{have}, el tuyo (Corral probó el {})", UV.0), &[&fix, "  corral install"]));
            } else if older {
                // Yours: uv's own installer's copy updates itself; any other, the way it came.
                let cmd = if uv_from(&uv) == UvFrom::Installer { Some("uv self update".to_string()) } else { update_hint("uv", &uv) };
                let fix = match &cmd {
                    Some(_) => trf!("uv {have} is yours, and older than the {} Corral was tested with; to update it:", "uv {have} es tuyo y más viejo que el {} que probó Corral; para actualizarlo:", UV.0),
                    None => trf!("uv {have} is yours, and older than the {} Corral was tested with: update it the way you installed it.", "uv {have} es tuyo y más viejo que el {} que probó Corral: actualízalo como lo instalaste.", UV.0),
                };
                let cmd = cmd.map(|c| format!("  {c}")).unwrap_or_default();
                let lines: Vec<&str> = [fix.as_str(), cmd.as_str()].into_iter().filter(|l| !l.is_empty()).collect();
                out.push(check("optional", State::Warn, "uv", trf!("{have}, yours (Corral was tested with {})", "{have}, el tuyo (Corral probó el {})", UV.0), &lines));
            } else {
                out.push(check("optional", State::Ok, "uv", trf!("{have} (Python console)", "{have} (consola de Python)"), &[]));
            }
            // Python, as R above: the version the console uses outside a project.
            if let Some((v, _)) = crate::versions::console_python(&env::home()) {
                out.push(check("optional", State::Ok, "Python", trf!("{v}, the console's", "{v}, el de la consola"), &[]));
            }
        }
        None if !asks() => out.push(check("installer", State::Download, "uv",
                               trf!("will download {} (the Python console; with Python and its packages, about 400 MB, once)",
                                    "descargo {} (la consola de Python; con Python y sus paquetes, unos 400 MB, una vez)", UV.0), &[])),
        None => out.push(check("optional", State::Warn, "uv", tr("without uv there is no Python console", "sin uv no hay consola de Python"),
                               &[tr("For Python in Corral, the installer asks about uv while it installs; or install it yourself:",
                                    "Para Python en Corral, el instalador pregunta por uv mientras instala; o instálalo tú:"),
                                 "  curl -LsSf https://astral.sh/uv/install.sh | sh"])),
    }
    // The plot viewer inside the terminal (ctrl+b f) draws with chafa, sharp or with characters.
    match which("chafa") {
        Some(_) => out.push(check("optional", State::Ok, "chafa", tr("plots inside the terminal (ctrl+b f)", "gráficos dentro de la terminal (ctrl+b f)"), &[])),
        None => {
            let cmd = format!("  {}", env::install_command("chafa"));
            out.push(check("optional", State::Warn, "chafa", tr("without chafa, plots show only in Mirador", "sin chafa, los gráficos se ven solo en Mirador"),
                           &[tr("chafa draws the plots inside the terminal (ctrl+b f); install it:", "chafa dibuja los gráficos dentro de la terminal (ctrl+b f); instálalo:"), &cmd]));
        }
    }
    // Found as the preview finds it: on the PATH only.
    out.push(quarto_check(env::which("quarto").map(|q| quarto_version(&q))));
    let places = and_list(&skill_places().iter().map(|(_, shown)| *shown).collect::<Vec<_>>());
    // The agent the layout opens: the one chosen, else the first one installed.
    let agent = tr("Agent", "Agente");
    let found: Vec<&str> = env::AGENTS.iter().filter(|(cmd, _)| env::which(cmd).is_some()).map(|(_, name)| *name).collect();
    match env::config().get("agent").str() {
        Some("none") => out.push(check("optional", State::Ok, agent, tr("none: the agent pane is a shell (corral config agent)", "ninguno: el panel del agente es una shell (corral config agent)"), &[])),
        Some(cmd) => out.push(check("optional", State::Ok, agent, &trf!("{}, your choice (corral config agent)", "{}, el que elegiste (corral config agent)", env::agent_name(cmd)), &[])),
        None if found.is_empty() => out.push(check("optional", State::Warn, agent,
            &trf!("none found ({}): the agent pane will be a shell", "no encontré ninguno ({}): el panel del agente será una shell", env::known_agents()),
            &[tr("Install one; Corral opens the first it finds, and Settings (ctrl+b space → Settings, agents) chooses another.", "Instala uno; Corral abre el primero que encuentre, y Ajustes (ctrl+b space → Ajustes, agentes) elige otro.")])),
        None => {
            let more = if found.len() > 1 { trf!("; also {}: Settings chooses (agents)", "; también {}: Ajustes elige (agentes)", found[1..].join(", ")) } else { String::new() };
            out.push(check("optional", State::Ok, agent, &trf!("{} in the agent pane{more}", "{} en el panel del agente{more}", found[0]), &[]));
        }
    }
    out.push(check("optional", State::Ok, tr("Skill for agents", "Skill para agentes"), trf!("goes in {places}", "la dejo en {places}"), &[]));
    let mut agents: Vec<&str> = hook_places().iter().map(|(_, agent)| *agent).collect();
    if opencode_plugin().is_some() {
        agents.push("opencode");
    }
    let hooked = and_list(&agents);
    if !hooked.is_empty() {
        out.push(check("optional", State::Ok, tr("Start hook for agents", "Hook de inicio para agentes"),
                       trf!("goes in {hooked}: started in a workspace with Corral, they hear that its consoles are there",
                            "lo dejo en {hooked}: al arrancar en un workspace con Corral, saben que sus consolas están ahí"), &[]));
    }
    let browser = tr("Browser", "Navegador");
    if is_wsl() {
        out.push(check("optional", State::Ok, browser, tr("the Windows one, for Mirador", "el de Windows, para Mirador"), &[]));
    } else if cfg!(target_os = "macos") {
        out.push(check("optional", State::Ok, browser, tr("your default one (open), for Mirador", "el que tengas por defecto (open), para Mirador"), &[]));
    } else if env::which("xdg-open").is_some() {
        out.push(check("optional", State::Ok, browser, tr("xdg-open, for Mirador", "xdg-open, para Mirador"), &[]));
    } else {
        out.push(check("optional", State::Warn, browser, tr("no xdg-open, so Mirador only shows its address", "sin xdg-open, Mirador solo muestra su dirección"),
                       &[tr("Install xdg-utils (on Ubuntu: sudo apt install xdg-utils).", "Instala xdg-utils (en Ubuntu: sudo apt install xdg-utils).")]));
    }
    if on_path(&bin()) {
        out.push(check("optional", State::Ok, "PATH", trf!("{} is on the PATH", "{} está en el PATH", short(&bin())), &[]));
    } else {
        out.push(check("optional", State::Warn, "PATH",
                       trf!("{} isn't on the PATH; R and the editor wouldn't find corral", "{} no está en el PATH; R y el editor no encontrarían corral", short(&bin())),
                       &[if cfg!(target_os = "macos") {
                             tr("Add this line at the end of ~/.zshrc and open a new terminal:",
                                "Agrega esta línea al final de ~/.zshrc y abre una terminal nueva:")
                         } else {
                             tr("Add this line at the end of ~/.bashrc (or ~/.zshrc) and open a new terminal:",
                                "Agrega esta línea al final de ~/.bashrc (o ~/.zshrc) y abre una terminal nueva:")
                         },
                         "  export PATH=\"$HOME/.local/bin:$PATH\""]));
    }
    let mine = bin().join("corral");
    if (mine.is_symlink() || mine.exists()) && !points_into(&mine, &target) {
        let real = std::fs::canonicalize(&mine).unwrap_or_else(|_| mine.clone());
        out.push(check("optional", State::Warn, tr("Another corral", "Otro corral"),
                       trf!("{} points to {}; I'll replace it with the new one", "{} apunta a {}; lo cambio por el nuevo", short(&mine), short(&real)), &[]));
    }
    if let Some(current) = env::which("corral") {
        if current.parent() != Some(bin().as_path()) && !points_into(&current, &target) {
            let fix = trf!("Delete it or put {} earlier on the PATH.", "Bórralo o pon {} antes en el PATH.", short(&bin()));
            out.push(check("optional", State::Warn, tr("Another corral", "Otro corral"),
                           trf!("there's one in {}; if it comes first on the PATH, it hides the new one",
                                "hay uno en {}; si va antes en el PATH, tapa al nuevo", short(&current)), &[&fix]));
        }
    }
    out
}

/// Print the check; true when nothing required is missing. With `offer` (the
/// installer can ask you), what it can bring itself stays out of the instructions:
/// when that is all that's missing, the question comes next (bring); otherwise it
/// says it will bring it when you run it again.
fn report(rows: &[Check], again: &str, offer: bool) -> bool {
    let s = style();
    let width = rows.iter().map(|r| r.name.chars().count()).max().unwrap_or(0);
    for (group, title) in [("required", tr("Required", "Necesario")), ("installer", tr("Provided by the installer", "Lo pone el instalador")),
                           ("optional", tr("Optional", "Opcional"))] {
        println!("\n{}{title}{}", s.bold, s.off);
        for r in rows.iter().filter(|r| r.group == group) {
            println!("  {} {}{}  {}", mark(&s, r.state), r.name, " ".repeat(width - r.name.chars().count()), r.detail);
        }
    }
    let ok = missing_steps(rows, again, offer, true);
    let optional: Vec<&Check> = rows.iter().filter(|r| r.state == State::Warn && !r.fix.is_empty()).collect();
    if !optional.is_empty() {
        println!("\n{}{}{}", s.dim, tr("Optional, whenever you like:", "Opcional, cuando quieras:"), s.off);
        for r in optional {
            println!("  • {}", r.fix[0]);
            for line in &r.fix[1..] {
                println!("    {}", line.trim_start());
            }
        }
    }
    ok
}

/// What to do about what is missing, step by step; true when nothing is. With `offer`,
/// what the installer can bring itself is left out of the steps (see report).
/// `unchanged` says nothing was installed yet (false after bring installed part of it).
fn missing_steps(rows: &[Check], again: &str, offer: bool, unchanged: bool) -> bool {
    let s = style();
    let blocking: Vec<&Check> = rows.iter().filter(|r| r.state == State::Missing).collect();
    let (later, manual): (Vec<&Check>, Vec<&Check>) = blocking.iter().partition(|r| offer && r.brings.is_some());
    if !manual.is_empty() {
        let n = manual.len();
        let what = if n == 1 {
            tr("1 thing is missing before installing.", "Falta 1 cosa antes de instalar.").to_string()
        } else {
            trf!("{n} things are missing before installing.", "Faltan {n} cosas antes de instalar.")
        };
        let note = if unchanged { tr(" Nothing was changed.", " No cambié nada.") } else { "" };
        println!("\n{}{}{what}{}{note}\n", s.red, s.bold, s.off);
        for (i, r) in manual.iter().enumerate() {
            println!("  {}. {}", i + 1, r.fix[0]);
            for line in &r.fix[1..] {
                if let Some(cmd) = line.strip_prefix("  ") {
                    println!("     {}{cmd}{}", s.bold, s.off);
                } else {
                    println!("     {line}");
                }
            }
        }
        if !later.is_empty() {
            let names: Vec<&str> = later.iter().filter_map(|r| r.brings.as_ref().map(|b| b.0.as_str())).collect();
            println!("\n  {}", trf!("When you run it again, the installer brings {} itself.",
                                    "Cuando lo vuelvas a correr, el instalador pone {} por su cuenta.", and_list(&names)));
        }
        println!("\n  {}\n     {}{again}{}", tr("Then run the installation again:", "Después vuelve a correr la instalación:"), s.bold, s.off);
    }
    blocking.is_empty()
}

/// Whether the installer can ask you something: a terminal, with /dev/tty to read the
/// answer from (the install line reads its script from a pipe). Not in CI or a log.
fn can_ask() -> bool {
    std::io::stdout().is_terminal() && std::fs::OpenOptions::new().read(true).write(true).open("/dev/tty").is_ok()
}

/// Whether the installer asks before each thing it brings: only with CORRAL_ASK=1. By
/// default it brings what it can (herdr, R packages, uv, the PATH line) and says what it
/// did, so an installation runs on its own, with or without a terminal.
fn asks() -> bool {
    std::env::var("CORRAL_ASK").is_ok_and(|v| !v.is_empty() && v != "0")
}

/// Yes, unless CORRAL_ASK=1: then the question, on the terminal (no terminal, no).
fn consent(question: &str) -> bool {
    !asks() || ask(question) == Some(true)
}

/// Enter, y, yes, s or sí: yes.
fn said_yes(answer: &str) -> bool {
    matches!(answer.trim().to_lowercase().as_str(), "" | "y" | "yes" | "s" | "si" | "sí")
}

/// A yes-or-no question on the terminal, where Enter says yes. The answer comes from
/// /dev/tty, since the install line reads its script from a pipe; None when there is
/// no terminal to ask in, or it ends without an answer (Ctrl+D): an empty line is Enter,
/// the end of input isn't.
fn ask(question: &str) -> Option<bool> {
    use std::io::{BufRead, Write};
    let tty = std::fs::OpenOptions::new().read(true).write(true).open("/dev/tty").ok()?;
    print!("{question} {} ", tr("[Y/n]", "[S/n]"));
    let _ = std::io::stdout().flush();
    let mut answer = String::new();
    match std::io::BufReader::new(tty).read_line(&mut answer) {
        Ok(0) | Err(_) => {
            println!();
            None
        }
        Ok(_) => Some(said_yes(&answer)),
    }
}

/// When all that is missing is what the installer can bring (herdr, or a newer one,
/// and jsonlite), it brings it (asking first with CORRAL_ASK=1). None when it didn't bring anything
/// (it couldn't ask, or you said no); otherwise whether everything came.
fn bring(rows: &[Check]) -> Option<bool> {
    let missing: Vec<&Check> = rows.iter().filter(|r| r.state == State::Missing).collect();
    if missing.is_empty() || missing.iter().any(|r| r.brings.is_none()) {
        return None;
    }
    let s = style();
    println!("\n{}{}{}", s.bold, tr("The installer brings what is missing:", "El instalador pone lo que falta:"), s.off);
    for r in &missing {
        println!("  • {}", r.brings.as_ref().map(|b| b.1.as_str()).unwrap_or_default());
    }
    if !consent(tr("Install it now?", "¿Lo instalo ahora?")) {
        return None;
    }
    println!();
    let mut all = true;
    for r in &missing {
        all &= match r.id {
            "herdr" => bring_herdr(),
            "herdr_old" => bring_herdr_update(),
            "r_packages" => bring_r_packages(),
            _ => false,
        };
    }
    Some(all)
}

/// `herdr update`, herdr's own updater (it checks what it downloads), when your herdr
/// is older than Corral needs. Its output shows as it goes.
fn bring_herdr_update() -> bool {
    let Some(h) = which("herdr") else { return false };
    println!("  … herdr update");
    let ran = Command::new(&h).arg("update").stdin(Stdio::null()).status().is_ok_and(|s| s.success());
    let v = version_of(&h, "--version");
    if ran && !v.is_empty() && as_tuple(&v) >= HERDR_MIN {
        step(&trf!("herdr {v}, updated with herdr update", "herdr {v}, actualizado con herdr update"), State::Ok);
        true
    } else {
        step(tr("herdr update didn't leave a version Corral can use; run it yourself to see why",
                "herdr update no dejó una versión que Corral pueda usar; córrelo tú para ver por qué"), State::Missing);
        false
    }
}

/// The line that puts ~/.local/bin on the PATH, in bash or zsh.
const PATH_LINE: &str = "export PATH=\"$HOME/.local/bin:$PATH\"";

/// ~/.local/bin on the PATH, so a new terminal finds herdr and corral. When it isn't,
/// the installer adds PATH_LINE to your shell's startup file (~/.bashrc or
/// ~/.zshrc), after a copy of it, as with the other files it edits. Uninstalling
/// leaves the line: other tools (herdr, uv) live there too. True when the line is in
/// that file now, added or already there.
fn path_step(saved: &mut Vec<String>) -> bool {
    use std::io::Write;
    if on_path(&bin()) {
        return false;
    }
    let shell = std::env::var("SHELL").unwrap_or_default();
    let rc = match Path::new(&shell).file_name().and_then(|n| n.to_str()) {
        Some("zsh") => ".zshrc",
        Some("bash") => ".bashrc",
        _ => return false,
    };
    let path = env::home().join(rc);
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    if text.lines().any(|l| l.trim() == PATH_LINE) {
        return true;
    }
    if asks() {
        println!("\n  {}", trf!("{} isn't on your PATH, so a new terminal won't find herdr or corral.",
                                "{} no está en tu PATH, así que una terminal nueva no encontrará herdr ni corral.", short(&bin())));
    }
    if !consent(&format!("  {}", trf!("Add it in ~/{rc}?", "¿Lo agrego en ~/{rc}?"))) {
        return false;
    }
    backup(&path, saved);
    let gap = if text.is_empty() { "" } else if text.ends_with('\n') { "\n" } else { "\n\n" };
    let block = format!("{gap}# Corral's installer: ~/.local/bin on the PATH (herdr, corral)\n{PATH_LINE}\n");
    let written = std::fs::OpenOptions::new().create(true).append(true).open(&path).and_then(|mut f| f.write_all(block.as_bytes()));
    match written {
        Ok(()) => {
            step(&trf!("~/.local/bin on the PATH, in ~/{rc}", "~/.local/bin en el PATH, en ~/{rc}"), State::Ok);
            true
        }
        Err(e) => {
            step(&format!("~/{rc}: {e}"), State::Warn);
            false
        }
    }
}

/// The file called `name` in a .tar.xz (Fresh's package on macOS), already checked
/// against its SHA-256. Corral's own code reads gzip but not xz, so the system's tar
/// (macOS's reads xz) unpacks it into a new private folder, removed afterwards.
fn tar_xz_member(data: &[u8], name: &str) -> Option<Vec<u8>> {
    use std::os::unix::fs::DirBuilderExt;
    let dir = std::env::temp_dir().join(format!("corral-unpack-{}", env::random_hex(8)));
    // Made here, so nobody else made it first.
    std::fs::DirBuilder::new().mode(0o700).create(&dir).ok()?;
    let archive = dir.join("package.tar.xz");
    let unpacked = std::fs::write(&archive, data).is_ok()
        && Command::new("tar").arg("-xf").arg(&archive).arg("-C").arg(&dir)
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success());
    // The program is at the top or one folder down (fresh-editor-aarch64-apple-darwin/fresh).
    let found = unpacked.then(|| {
        std::iter::once(dir.join(name))
            .chain(std::fs::read_dir(&dir).into_iter().flatten().flatten().map(|e| e.path().join(name)))
            .find(|p| p.is_file()).and_then(|p| std::fs::read(p).ok())
    }).flatten();
    let _ = std::fs::remove_dir_all(&dir);
    found
}

/// Whether the installer may run sudo without asking: you said yes to something that
/// needs it and gave your password (sudo_now), or there is no terminal and sudo needs no
/// password (a container, CI), where an installation runs on its own. Then rig installs
/// R system-wide and pak the system libraries R's packages need (on Linux).
static SUDO_OK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn sudo_ok() -> bool {
    SUDO_OK.load(std::sync::atomic::Ordering::Relaxed)
}

/// No terminal, no CORRAL_ASK, and sudo works without a password (or this is root).
fn unattended_sudo() -> bool {
    !can_ask() && !asks() && (crate::os::euid() == 0
        || Command::new("sudo").args(["-n", "true"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
            .status().is_ok_and(|s| s.success()))
}

/// Your password, right after you said yes, so what follows runs on its own: sudo keeps
/// it for some minutes, and rig and pak use it then.
fn sudo_now() -> bool {
    let ok = crate::os::euid() == 0 || {
        println!("  {}", tr("sudo asks for your password, to install as administrator:", "sudo pide tu contraseña, para instalar como administrador:"));
        Command::new("sudo").arg("-v").status().is_ok_and(|s| s.success())
    };
    SUDO_OK.store(ok, std::sync::atomic::Ordering::Relaxed);
    ok
}

/// Without R: whether to install it now, with rig. With a terminal, one question (Enter
/// says yes) and then your password, once; without one, only where sudo needs no
/// password. Your own R, wherever it is, is the one Corral uses: it never adds another.
fn r_question() -> bool {
    if crate::versions::rscript().or_else(|| which("Rscript")).is_some() || which("R").is_some() {
        return false;
    }
    // No terminal: on its own only without CORRAL_ASK=1, which means "ask first" (sudo_ok
    // already holds that).
    if !can_ask() {
        return sudo_ok() || (!asks() && rig_without_sudo());
    }
    println!("\n  {}", tr("R isn't installed. Corral can install it with rig, Posit's R installation manager: R's current release, where Positron, VS Code and RStudio find it, with pak and Posit's package repository. Without R, Corral works in Python and SQL.",
                          "R no está instalado. Corral puede instalarlo con rig, el instalador de R de Posit: la versión actual de R, donde la encuentran Positron, VS Code y RStudio, con pak y el repositorio de paquetes de Posit. Sin R, Corral funciona en Python y SQL."));
    // Your password only when rig installs for the whole system: a rig of yours in user mode
    // puts R in your home folder, without sudo.
    ask(&format!("  {}", tr("Install R?", "¿Instalo R?"))) == Some(true) && (rig_without_sudo() || sudo_now())
}

/// Whether the rig that would install R does it in your home folder (its user mode, from
/// RIG_MODE or its configuration), which needs no sudo. Corral's own rig has no
/// configuration, so it runs in admin mode unless RIG_MODE says user; rig 0.7 has no user mode.
fn rig_without_sudo() -> bool {
    match std::env::var("RIG_MODE") {
        Ok(m) if !m.is_empty() => m == "user",
        _ => which("rig").is_some_and(|r| rig_user_mode(&r)),
    }
}

fn rig_user_mode(rig: &Path) -> bool {
    output(Command::new(rig).args(["config", "get", "mode"]).stdin(Stdio::null()).stderr(Stdio::null()))
        .is_ok_and(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).trim() == "user")
}

/// R with rig (yours, or one it brings): `rig add release`, which installs R system-wide,
/// running sudo only for what needs it, and sets up pak and Posit's repository. What rig
/// says goes to the R log. Then the R it added, from `rig list` (rig 0.7 has no --json
/// for add) or the PATH. True once that R is there.
fn r_with_rig() -> bool {
    let Some(rig) = which("rig").or_else(bring_rig) else { return false };
    println!("  {}", tr("… installing R with rig (a few minutes)", "… instalo R con rig (unos minutos)"));
    let log = r_log();
    let _ = std::fs::create_dir_all(log.parent().unwrap_or(Path::new(".")));
    let to_log = || open_private_log(&log).map(Stdio::from).unwrap_or_else(Stdio::null);
    // net: r-install: rig downloads R (Posit's build on Linux, CRAN's installer on macOS) and pak
    let added = Command::new(&rig).args(["add", "release"]).stdin(Stdio::null()).stdout(to_log()).stderr(to_log())
        .status().is_ok_and(|s| s.success());
    // Looked for even when rig failed: it may have installed R and stopped at a later step
    // (pak, say). There was no R before, so an R now is rig's.
    let list = crate::versions::rig_versions_at(&rig).unwrap_or_default();
    let release = list.iter().find(|i| i.detail.split(", ").any(|a| a == "release")).or_else(|| list.iter().find(|i| i.default));
    let binary = release.and_then(|i| i.binary.clone()).filter(|b| b.is_file()).or_else(|| which("R"));
    let Some(binary) = binary else {
        step(&trf!("couldn't install R with rig: Corral works in Python and SQL. What rig said: {}",
                   "no pude instalar R con rig: Corral funciona en Python y SQL. Lo que dijo rig: {}", short(&log)), State::Warn);
        return false;
    };
    // rig links R and Rscript into /usr/local/bin; this run finds them even if that isn't on its PATH.
    if which("R").is_none() {
        if let Some(dir) = binary.parent() {
            let path = std::env::var("PATH").unwrap_or_default();
            std::env::set_var("PATH", format!("{}:{path}", dir.display()));
        }
    }
    let version = version_of(&binary, "--version");
    if added {
        step(&trf!("R {version} in {}, installed with rig", "R {version} en {}, instalado con rig", short(&binary)), State::Ok);
    } else {
        step(&trf!("R {version} in {}, though rig stopped before finishing; Corral goes on with it. What rig said: {}",
                   "R {version} en {}, aunque rig se detuvo antes de terminar; Corral sigue con él. Lo que dijo rig: {}", short(&binary), short(&log)), State::Warn);
    }
    true
}

/// rig into ~/.local, from its GitHub release and checked against RIG's SHA-256, unpacked
/// as rig's install page says (bin/rig and its share folder).
fn bring_rig() -> Option<PathBuf> {
    let (v, files) = RIG;
    let (url, sha) = files[SYSTEM];
    println!("  {}", trf!("… downloading rig {v}", "… descargando rig {v}"));
    // net: tools
    let data = setup::download(&url.replace("{v}", v)).map_err(|e| step(&e, State::Warn)).ok()?;
    setup::checked(&format!("rig {v}"), &data, sha).map_err(|e| step(&e, State::Warn)).ok()?;
    let local = bin().parent()?.to_path_buf();
    let archive = state().join(format!("corral/rig-{v}.tar.gz"));
    let unpacked = std::fs::create_dir_all(archive.parent()?).and_then(|_| std::fs::create_dir_all(&local))
        .and_then(|_| std::fs::write(&archive, &data)).is_ok()
        && Command::new("tar").arg("-xzf").arg(&archive).arg("-C").arg(&local).stdin(Stdio::null()).status().is_ok_and(|s| s.success());
    let _ = std::fs::remove_file(&archive);
    let exe = local.join("bin/rig");
    if !unpacked || !exe.is_file() {
        step(&trf!("rig {v}: couldn't unpack it into {}", "rig {v}: no pude desempacarlo en {}", short(&local)), State::Warn);
        return None;
    }
    step(&trf!("rig {v} in {}, SHA-256 checked", "rig {v} en {}, SHA-256 comprobado", short(&exe)), State::Ok);
    Some(exe)
}

/// New installations start in the balanced profile: only risky requests wait for your
/// approval. One from before it, which never set `agents`, asked for every request; an
/// update keeps that, written out, instead of loosening it unasked.
/// Returns whether the install record may say this installation runs balanced by default
/// (`agents_default`): not while one from before balanced still has its ask unsaved.
/// The version an update to `version` came from, for its release notes (corral news):
/// the one in the record before, when it is another; a repair of the same version keeps
/// what that record had, and a fresh install has none.
fn updated_from<'a>(before: &'a Value, version: &str) -> Option<&'a str> {
    match before.get("version").str() {
        Some(v) if v != version => Some(v),
        _ => before.get("updated_from").str(),
    }
}

fn keep_approvals(before: &Value) -> bool {
    let mut cfg = env::config();
    let legacy = before.get("version").str().is_some() && before.get("agents_default").is_null();
    // Settings that can't be read stay as they are, for you to repair: written over, what
    // was in them would be lost. Until then every agent request asks (eval::access_setting),
    // and the record stays as from before, so a repair without agents still asks.
    if env::config_unreadable(&cfg) {
        step(&trf!("your settings ({}) can't be read; I left them as they are, and every agent request asks until you repair them or run corral profile",
                   "tus ajustes ({}) no se pueden leer; los dejé como están, y cada petición de un agente pregunta hasta que los repares o corras corral profile",
                   crate::theme::corral_config_file().display()), State::Warn);
        return !legacy;
    }
    if !keeps_ask(before, &cfg) {
        return true;
    }
    cfg.set("agents", "ask".into());
    // Unsaved, the new version would read no setting and run balanced: stop before it is in.
    if let Err(e) = crate::theme::try_write_config(&cfg) {
        step(&trf!("couldn't save your approvals as they were ({e}); the update stopped before installing the new version, so your rules didn't loosen",
                   "no pude guardar tus aprobaciones como estaban ({e}); la actualización se detuvo antes de instalar la versión nueva, así que tus reglas no se aflojaron"), State::Missing);
        std::process::exit(1);
    }
    step(tr("approvals as they were: every agent request asks (corral profile balanced asks only for risky ones)",
            "aprobaciones como estaban: cada petición de un agente pregunta (corral profile balanced pregunta solo por lo riesgoso)"), State::Ok);
    true
}

/// An update from a version before balanced (its install record has a version but not
/// the `agents_default` mark every install has written since), whose settings never chose
/// `agents`: it ran with every request asking, and keeps that. A reinstall or update of
/// an installation that started balanced has the mark, and stays balanced.
fn keeps_ask(before: &Value, cfg: &Value) -> bool {
    before.get("version").str().is_some() && before.get("agents_default").is_null() && cfg.get("agents").is_null()
}

/// Where a uv came from. uv's own installer leaves a receipt naming the folder it wrote
/// to, and `uv self update` works only for that copy. The uv Corral brings (bring_uv) is
/// a plain file in ~/.local/bin that Corral marks (uv_mark), and follows Corral as its
/// other copies do. A plain file there with neither receipt nor mark was put there by
/// hand, or by a Corral from before the mark: yours, which Corral replaces only if you say
/// yes (update_yours). Any other (Homebrew, pip, pipx, cargo, a package) is yours, updated
/// the way it came.
#[derive(Debug, PartialEq)]
enum UvFrom {
    Installer,
    Corral,
    Placed,
    Other,
}

fn uv_from(uv: &Path) -> UvFrom {
    let config = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()).map(PathBuf::from)
        .unwrap_or_else(|| env::home().join(".config"));
    uv_from_at(uv, &bin(), &config.join("uv/uv-receipt.json"), &env::home(), &uv_mark())
}

fn uv_from_at(uv: &Path, bin: &Path, receipt: &Path, home: &Path, mark: &Path) -> UvFrom {
    let folder = uv.parent().map(|p| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()));
    let prefix = std::fs::read_to_string(receipt).ok().and_then(|r| {
        let at = r.find("\"install_prefix\"")?;
        let rest = r[at..].split_once(':')?.1.trim_start().strip_prefix('"')?;
        rest.split_once('"').map(|(p, _)| PathBuf::from(p))
    });
    let prefix = prefix.map(|p| std::fs::canonicalize(&p).unwrap_or(p));
    if prefix.is_some() && prefix == folder {
        return UvFrom::Installer;
    }
    // pip install --user puts a plain uv in ~/.local/bin too, and records it next to Python.
    let from_pip = std::fs::read_dir(home.join(".local/lib")).into_iter().flatten().flatten().any(|python| {
        std::fs::read_dir(python.path().join("site-packages")).into_iter().flatten().flatten()
            .any(|d| d.file_name().to_string_lossy().starts_with("uv-") && d.file_name().to_string_lossy().ends_with(".dist-info"))
    });
    let plain = std::fs::symlink_metadata(uv).is_ok_and(|m| m.file_type().is_file());
    if uv != bin.join("uv") || !plain || from_pip {
        return UvFrom::Other;
    }
    let marked = std::fs::read_to_string(mark).ok().is_some_and(|m| Some(m.trim().to_string()) == uv_stamp(uv));
    if marked { UvFrom::Corral } else { UvFrom::Placed }
}

/// Your own uv and herdr, when older than the versions Corral was tested with (and new
/// enough to work: an herdr below HERDR_MIN is required, and brought before this). Both
/// update themselves in place, so with a terminal one question offers them together, and
/// Enter says yes; without one, nothing of yours is touched and the checklist already
/// said how. Corral never downgrades: yours newer than the tested ones stay. herdr is
/// asked about even when Corral brought it: it's the terminal you may be working in.
fn update_yours() {
    // (name, program, version, its own updater's arguments; None: Corral puts the tested one in its place)
    let mut list: Vec<(&str, PathBuf, String, Option<&[&str]>)> = Vec::new();
    if let Some(uv) = which("uv") {
        let have = version_of(&uv, "--version");
        if !have.is_empty() && as_tuple(&have) < as_tuple(UV.0) {
            match uv_from(&uv) {
                UvFrom::Installer => list.push(("uv", uv, have, Some(&["self", "update"]))),
                UvFrom::Placed => list.push(("uv", uv, have, None)),
                UvFrom::Corral | UvFrom::Other => {}
            }
        }
    }
    if let Some(h) = which("herdr") {
        let have = version_of(&h, "--version");
        if !have.is_empty() && as_tuple(&have) >= HERDR_MIN && as_tuple(&have) < as_tuple(HERDR.0) {
            list.push(("herdr", h, have, Some(&["update"])));
        }
    }
    if list.is_empty() || !can_ask() {
        return;
    }
    let names: Vec<String> = list.iter().map(|(n, _, have, _)| format!("{n} {have}")).collect();
    println!("\n  {}", trf!("Yours, and older than the versions Corral was tested with: {}.",
                            "Tuyos, y más viejos que las versiones que probó Corral: {}.",
                            and_list(&names.iter().map(String::as_str).collect::<Vec<_>>())));
    if ask(&format!("  {}", tr("Update yours too?", "¿Actualizo también los tuyos?"))) != Some(true) {
        return;
    }
    for (name, program, have, how) in list {
        let Some(args) = how else {
            // uv self update can't update it: the tested uv, checked, in its place.
            println!("  {}", trf!("… uv {have} → {}, in its place", "… uv {have} → {}, en su lugar", UV.0));
            bring_uv();
            continue;
        };
        println!("  … {name} {}", args.join(" "));
        // net: tools: uv's and herdr's own updaters, which fetch their newest release
        let out = Command::new(&program).args(args).stdin(Stdio::null()).output();
        let now = version_of(&program, "--version");
        match out {
            Ok(o) if o.status.success() && !now.is_empty() => step(&trf!("{name} {have} → {now}", "{name} {have} → {now}"), State::Ok),
            Ok(o) => {
                let why = String::from_utf8_lossy(&o.stderr).lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim().to_string();
                step(&trf!("{name} stays at {have}: {why}", "{name} sigue en {have}: {why}"), State::Warn);
            }
            Err(e) => step(&trf!("{name} stays at {have}: {e}", "{name} sigue en {have}: {e}"), State::Warn),
        }
    }
}

/// How to update a program of yours, by where it is: uv's tools (`uv tool upgrade`),
/// pipx, DuckDB's own install folder (its install script), cargo, Homebrew. None when
/// the place doesn't say.
fn update_hint(name: &str, path: &Path) -> Option<String> {
    let real = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let text = real.to_string_lossy();
    let package = |p: &str| -> String {
        // uv tools: ~/.local/share/uv/tools/<package>/bin/<name>
        text.split("/uv/tools/").nth(1).and_then(|t| t.split('/').next()).unwrap_or(p).to_string()
    };
    if text.contains("/uv/tools/") {
        Some(format!("uv tool upgrade {}", package(name)))
    } else if let Some(pkg) = text.split("/pipx/venvs/").nth(1).and_then(|t| t.split('/').next()) {
        Some(format!("pipx upgrade {pkg}"))
    } else if text.contains("/.duckdb/cli/") {
        Some("curl https://install.duckdb.org | sh".into())
    } else if text.contains("/.cargo/bin/") {
        Some(format!("cargo install {}", if name == "fresh" { "fresh-editor" } else { name }))
    } else if let Some(formula) = text.split("/Cellar/").nth(1).and_then(|t| t.split('/').next()) {
        // Homebrew's formula, which may not be the program's name (fresh-editor for fresh).
        Some(format!("brew upgrade {formula}"))
    } else if text.contains("/homebrew/") || text.contains("/linuxbrew/") {
        Some(format!("brew upgrade {name}"))
    } else {
        None
    }
}

/// herdr into ~/.local/bin, from its GitHub release and checked against HERDR's
/// SHA-256 before it is written.
fn bring_herdr() -> bool {
    let (v, files) = HERDR;
    let (url, sha) = files[SYSTEM];
    println!("  {}", trf!("… downloading herdr {v}", "… descargando herdr {v}"));
    // net: tools
    let data = match setup::download(&url.replace("{v}", v)) {
        Ok(d) => d,
        Err(e) => {
            step(&e, State::Missing);
            return false;
        }
    };
    if let Err(e) = setup::checked(&format!("herdr {v}"), &data, sha) {
        step(&e, State::Missing);
        return false;
    }
    let exe = match place_in_bin("herdr", &data) {
        Ok(exe) => exe,
        Err(e) => {
            step(&format!("herdr: {e}"), State::Missing);
            return false;
        }
    };
    step(&trf!("herdr {v} in {}, SHA-256 checked", "herdr {v} en {}, SHA-256 comprobado", short(&exe)), State::Ok);
    true
}

/// The version of Corral's own copy of a program it downloads (DOWNLOADS): the folder
/// tools/bin/NAME leads to (fresh-0.5.9), or, from a Corral before tools/bin, the one
/// its link in ~/.local/bin led to. None when it has none yet.
fn corral_tool_version(name: &str) -> Option<String> {
    let old = bin().join(name);
    copy_version(&env::corral_tool(name), name)
        .or_else(|| std::fs::read_link(&old).is_ok_and(|t| t.starts_with(tools())).then(|| copy_version(&old, name)).flatten())
}

fn copy_version(link: &Path, name: &str) -> Option<String> {
    let real = std::fs::canonicalize(link).ok()?;
    real.parent()?.file_name()?.to_str()?.strip_prefix(&format!("{name}-")).map(String::from)
}

/// A program into ~/.local/bin, whole or not at all: written next to it as
/// `.<name>.part`, made executable, then renamed into place.
fn place_in_bin(name: &str, data: &[u8]) -> std::io::Result<PathBuf> {
    place_in(&bin(), name, data)
}

/// place_in_bin, into `dir`.
fn place_in(dir: &Path, name: &str, data: &[u8]) -> std::io::Result<PathBuf> {
    let (exe, part) = (dir.join(name), dir.join(format!(".{name}.part")));
    let written = std::fs::create_dir_all(dir).and_then(|_| std::fs::write(&part, data))
        .and_then(|_| std::fs::set_permissions(&part, std::fs::Permissions::from_mode(0o755)))
        .and_then(|_| std::fs::rename(&part, &exe));
    if written.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    written.map(|_| exe)
}

/// uv for the Python console, when it's missing: the installer brings it (asking first
/// with CORRAL_ASK=1). Without uv there is no Python console, and with it python_ready,
/// right after, gets Python and the console's packages once. A no: the checklist's hint
/// says how to add it later.
fn uv_step() {
    if let Some(uv) = which("uv") {
        // Corral's own copy, older than UV: replaced by the tested one, as its other copies are.
        let have = version_of(&uv, "--version");
        if !have.is_empty() && as_tuple(&have) < as_tuple(UV.0) && uv_from(&uv) == UvFrom::Corral {
            println!("  {}", trf!("… Corral's uv, {have} → {}", "… el uv de Corral, {have} → {}", UV.0));
            bring_uv();
        }
        return;
    }
    if asks() {
        println!("\n  {}", tr("uv isn't installed, so there's no Python console. With uv, it also gets Python and the console's packages, once (about 400 MB on disk).",
                              "uv no está instalado, así que no hay consola de Python. Con uv también trae Python y los paquetes de la consola, una vez (unos 400 MB en disco)."));
    }
    if consent(&format!("  {}", trf!("Install uv {}?", "¿Instalo uv {}?", UV.0))) {
        bring_uv();
    }
}

/// The programs uv's archive brings, in the order they go in: uv last. Its version is what
/// tells a later install whether to bring them again (uv_step, update_yours), so if uvx
/// can't go in, uv stays as it was and the next install brings both.
const UV_PROGRAMS: [&str; 2] = ["uvx", "uv"];

/// Each program into `dir` (place_in), in order, stopping at the first that can't go in.
fn place_all(dir: &Path, programs: &[(&str, Vec<u8>)]) -> Result<(), String> {
    for (name, program) in programs {
        place_in(dir, name, program).map_err(|e| format!("{name}: {e}"))?;
    }
    Ok(())
}

/// uv and uvx into ~/.local/bin, from uv's GitHub release and checked against UV's
/// SHA-256 before anything is written.
fn bring_uv() -> bool {
    let (v, files) = UV;
    let (url, sha) = files[SYSTEM];
    println!("  {}", trf!("… downloading uv {v}", "… descargando uv {v}"));
    // net: tools
    let data = match setup::download(&url.replace("{v}", v)) {
        Ok(d) => d,
        Err(e) => {
            step(&e, State::Warn);
            return false;
        }
    };
    if let Err(e) = setup::checked(&format!("uv {v}"), &data, sha) {
        step(&e, State::Warn);
        return false;
    }
    let Ok(tar) = zip::gunzip(&data) else {
        step(&trf!("uv {v}: the download isn't a .tar.gz", "uv {v}: lo descargado no es un .tar.gz"), State::Warn);
        return false;
    };
    // Both out of the archive before either is placed, so a bad archive replaces nothing.
    let mut programs = Vec::new();
    for name in UV_PROGRAMS {
        let Some(program) = zip::tar_member(&tar, name) else {
            step(&trf!("uv {v}: the download doesn't contain {name}", "uv {v}: lo descargado no trae {name}"), State::Warn);
            return false;
        };
        programs.push((name, program));
    }
    if let Err(e) = place_all(&bin(), &programs) {
        step(&e, State::Warn);
        return false;
    }
    mark_uv(&bin().join("uv"), &uv_mark());
    step(&trf!("uv {v} in {}, SHA-256 checked", "uv {v} en {}, SHA-256 comprobado", short(&bin().join("uv"))), State::Ok);
    true
}

/// Where Corral notes the uv it placed (its size and time), so it knows that copy from one
/// you put in ~/.local/bin yourself.
fn uv_mark() -> PathBuf {
    data().join("corral/uv-placed")
}

fn uv_stamp(uv: &Path) -> Option<String> {
    let m = std::fs::symlink_metadata(uv).ok()?;
    let secs = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
    Some(format!("{} {secs}", m.len()))
}

fn mark_uv(uv: &Path, mark: &Path) {
    if let Some(stamp) = uv_stamp(uv) {
        let _ = std::fs::create_dir_all(mark.parent().unwrap_or(Path::new(".")));
        let _ = std::fs::write(mark, stamp);
    }
}

/// "httpgd 2.1.4": an R package with the version R now loads, for the steps that put
/// packages in; just the names when R can't say.
fn with_versions(r: &Path, pkgs: &[&str]) -> String {
    let vers = setup::r_package_versions(r, pkgs);
    and_list(&pkgs.iter().zip(&vers).map(|(p, v)| match v { Some(v) => format!("{p} {v}"), None => p.to_string() }).collect::<Vec<_>>()
        .iter().map(String::as_str).collect::<Vec<_>>())
}

/// jsonlite, if it's missing, into your R library (r_install).
fn bring_r_packages() -> bool {
    let Some(r) = crate::versions::rscript().or_else(|| which("Rscript")) else { return false };
    let has = setup::r_packages(&r, &R_NEEDS);
    let missing: Vec<&str> = R_NEEDS.into_iter().zip(has).filter(|(_, h)| !h).map(|(p, _)| p).collect();
    if missing.is_empty() {
        return true;
    }
    let names = and_list(&missing);
    println!("  {}", trf!("… installing {names} in your R library (seconds; a few minutes if they have to compile)",
                          "… instalo {names} en tu biblioteca de R (segundos; unos minutos si hay que compilarlos)"));
    if r_install(&r, &missing) {
        let names = with_versions(&r, &missing);
        step(&trf!("{names} in your R library", "{names} en tu biblioteca de R"), State::Ok);
        true
    } else {
        step(&trf!("couldn't install {names}", "no pude instalar {names}"), State::Missing);
        system_libs_step(&r, &missing);
        false
    }
}

// ----------------------------------------------------------------------- install steps

/// Copy a tree; `.git` and `__pycache__` stay out, and of rs/target only the built command.
fn copy_tree(from: &Path, to: &Path, root: &Path) -> Result<(), String> {
    std::fs::create_dir_all(to).map_err(|e| format!("{}: {e}", to.display()))?;
    for entry in std::fs::read_dir(from).map_err(|e| e.to_string())?.flatten() {
        let name = entry.file_name();
        let (src, dst) = (entry.path(), to.join(&name));
        let rel = src.strip_prefix(root).unwrap_or(&src).to_path_buf();
        if name == ".git" || name == "__pycache__" {
            continue;
        }
        if rel.starts_with("rs/target") && rel != Path::new("rs/target") && rel != Path::new("rs/target/release")
            && rel != Path::new("rs/target/release/corral") {
            continue;
        }
        let kind = entry.file_type().map_err(|e| e.to_string())?;
        if kind.is_symlink() {
            let target = std::fs::read_link(&src).map_err(|e| e.to_string())?;
            symlink(target, &dst).map_err(|e| e.to_string())?;
        } else if kind.is_dir() {
            copy_tree(&src, &dst, root)?;
        } else {
            std::fs::copy(&src, &dst).map_err(|e| format!("{}: {e}", src.display()))?;
        }
    }
    Ok(())
}

/// A Mirador that was running goes on as the version just installed (plots::renew_mirador).
fn mirador_step(exe: &Path, folder: &Path, v: &str) {
    match crate::plots::renew_mirador(exe, folder) {
        Some(Ok(())) => step(&trf!("Mirador was open: it goes on as {v}. If its window still shows the other version, reload it",
                                   "Mirador estaba abierto: sigue con la {v}. Si su ventana todavía muestra la otra versión, recárgala"), State::Ok),
        Some(Err(e)) => step(&trf!("Mirador is still the one from before ({e}): corral mirador --stop, and open it again",
                                   "Mirador sigue siendo el de antes ({e}): corral mirador --stop, y ábrelo de nuevo"), State::Warn),
        None => {}
    }
}

/// Copy the downloaded Corral to its folder, replacing an earlier copy.
fn place(src: &Path) -> Result<PathBuf, String> {
    let d = dest();
    let name = d.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "corral-term".into());
    let (new, old) = (d.with_file_name(format!("{name}.nuevo")), d.with_file_name(format!("{name}.anterior")));
    for p in [&new, &old] {
        if is_corral_dir(p) {
            let _ = std::fs::remove_dir_all(p);
        }
    }
    copy_tree(src, &new, src)?;
    if d.exists() {
        std::fs::rename(&d, &old).map_err(|e| e.to_string())?;
    }
    std::fs::rename(&new, &d).map_err(|e| e.to_string())?;
    if is_corral_dir(&old) {
        let _ = std::fs::remove_dir_all(&old);
    }
    step(&trf!("Corral in {}", "Corral en {}", short(&d)), State::Ok);
    Ok(d)
}

/// Corral's own copy of a program, at the version it was tested with: downloaded when it
/// isn't there, whether or not you have one of your own, and tools/bin/NAME pointed at
/// it, which is what Corral runs (env::corral_tool). ~/.local/bin/NAME leads there too
/// when it is Corral's link, or when you have none, so your terminal finds it; a program
/// of yours is never shadowed. Other versions of Corral's copy go once this one is in place.
fn corral_copy(name: &str, shown: &str, v: &str, what: &str, (url, sha): (&str, &str), done: &mut Value) {
    let exe = tools().join(format!("{name}-{v}")).join(name);
    // A copy already there is used only if it answers (a broken one from an older Corral
    // is downloaded again).
    let works = exe.is_file() && !version_of(&exe, "--version").is_empty();
    if !works && !download(name, shown, v, what, url, sha, done) {
        // Without the tested copy, a link to one that doesn't answer goes, so Corral uses the
        // one on your PATH meanwhile, as the message says; a link to a working copy, older
        // or not, stays.
        drop_broken_link(&env::corral_tool(name));
        return;
    }
    if let Err(e) = link(&exe, &env::corral_tool(name)) {
        return step(&e, State::Warn);
    }
    let at = bin().join(name);
    let ours = std::fs::read_link(&at).is_ok_and(|t| t.starts_with(tools()));
    if ours || (std::fs::symlink_metadata(&at).is_err() && which(name).is_none()) {
        let _ = link(&env::corral_tool(name), &at);
    }
    let keep = format!("{name}-{v}");
    for e in std::fs::read_dir(tools()).into_iter().flatten().flatten() {
        let n = e.file_name().to_string_lossy().into_owned();
        if n.starts_with(&format!("{name}-")) && n != keep && e.file_type().is_ok_and(|t| t.is_dir()) {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

/// A link that leads nowhere, or to a program that doesn't answer --version, removed.
fn drop_broken_link(link: &Path) {
    if std::fs::symlink_metadata(link).is_ok() && (!link.is_file() || version_of(link, "--version").is_empty()) {
        let _ = std::fs::remove_file(link);
    }
}

/// A program's download, checked against its SHA-256 and written into Corral's tools
/// folder (tools/NAME-VERSION/NAME). True once it's there.
fn download(name: &str, shown: &str, v: &str, what: &str, url_t: &str, sha: &str, done: &mut Value) -> bool {
    let url = url_t.replace("{v}", v);
    println!("  {}", trf!("… downloading {shown} {v} ({what})", "… descargando {shown} {v} ({what})"));
    // net: tools
    let data = match setup::download(&url) {
        Ok(d) => d,
        Err(e) => {
            step(&trf!("couldn't download {shown}: {e}. corral install tries again; meanwhile Corral uses one on your PATH, if you have it.",
                       "no pude descargar {shown}: {e}. corral install lo reintenta; mientras tanto Corral usa uno de tu PATH, si lo tienes."), State::Warn);
            return false;
        }
    };
    if let Err(e) = setup::checked(&format!("{shown} {v}"), &data, sha) {
        step(&e, State::Warn);
        return false;
    }
    let program = if url.ends_with(".tar.gz") {
        zip::gunzip(&data).ok().and_then(|tar| zip::tar_member(&tar, name))
    } else if url.ends_with(".tar.xz") {
        tar_xz_member(&data, name)
    } else {
        zip::gunzip(&data).ok()
    };
    let Some(program) = program else {
        step(&trf!("{shown}: the download doesn't contain the program", "{shown}: el archivo descargado no trae el programa"), State::Warn);
        return false;
    };
    let folder = tools().join(format!("{name}-{v}"));
    let _ = std::fs::remove_dir_all(&folder);
    // Whole or not at all: written and made runnable beside it, then renamed into place,
    // so a failed write never leaves a program that looks installed.
    let (exe, part) = (folder.join(name), folder.join(format!(".{name}.part")));
    let written = std::fs::create_dir_all(&folder).and_then(|_| std::fs::write(&part, program))
        .and_then(|_| std::fs::set_permissions(&part, std::fs::Permissions::from_mode(0o755)))
        .and_then(|_| std::fs::rename(&part, &exe));
    if let Err(e) = written {
        let _ = std::fs::remove_dir_all(&folder);
        step(&format!("{shown}: {e}"), State::Warn);
        return false;
    }
    let mut list = done.get("tools").arr().to_vec();
    list.push(name.into());
    done.set("tools", Value::Arr(list));
    step(&trf!("{shown} {v}, Corral's copy in {}, SHA-256 checked", "{shown} {v}, la copia de Corral en {}, SHA-256 comprobado", short(&folder)), State::Ok);
    true
}

fn ark() {
    if data().join("corral/ark").join(ARK_VERSION).join("ark").is_file() {
        step(&trf!("Ark {ARK_VERSION}, you already had it", "Ark {ARK_VERSION}, ya lo tenías"), State::Ok);
    } else {
        println!("  {}", trf!("… downloading Ark {ARK_VERSION} (the R console)", "… descargando Ark {ARK_VERSION} (la consola de R)"));
        match setup::install_ark(ARK_VERSION) {
            Ok(_) => step(&trf!("Ark {ARK_VERSION}, SHA-256 checked", "Ark {ARK_VERSION}, SHA-256 comprobado"), State::Ok),
            Err(e) => step(&trf!("{e}. The R console will be plain R; corral ark --install tries again.",
                                 "{e}. La consola de R será R normal; corral ark --install lo reintenta."), State::Warn),
        }
    }
    let removed = remove_unused_arks();
    if !removed.is_empty() {
        step(&trf!("older Ark versions nothing uses, removed: {}", "versiones viejas de Ark que nada usa, borradas: {}", removed.join(", ")), State::Ok);
    }
}

/// Corral's Ark versions it would never start: the console runs the newest one in its
/// folder (console::ark_binary) or the one `corral config ark_bin` names, so every other
/// is removed, except the one this Corral was tested with. The names it removed.
fn remove_unused_arks() -> Vec<String> {
    let cfg = env::config();
    // The one the console runs without ark_bin, and ark_bin's: clearing it goes back to the first.
    let in_use: Vec<PathBuf> = [crate::console::newest_ark(), cfg.get("ark_bin").str().map(PathBuf::from)].into_iter().flatten().collect();
    unused_arks(&data().join("corral/ark"), &in_use).into_iter()
        .filter_map(|d| { let name = d.file_name()?.to_string_lossy().into_owned(); std::fs::remove_dir_all(&d).ok().map(|_| name) }).collect()
}

/// The version folders under `dir` with an Ark in them that none of `in_use` (Ark
/// programs) is in, and that aren't the version this Corral was tested with, sorted. A
/// link there isn't a folder Corral downloaded: neither it nor what it points to is listed.
fn unused_arks(dir: &Path, in_use: &[PathBuf]) -> Vec<PathBuf> {
    // The folder of each program, through a link to it (ark_bin = ~/.local/bin/ark) and as named.
    let used: Vec<PathBuf> = in_use.iter().flat_map(|p| [
        std::fs::canonicalize(p).ok().and_then(|r| r.parent().map(Path::to_path_buf)),
        p.parent().and_then(|d| std::fs::canonicalize(d).ok()),
    ]).flatten().collect();
    let mut out: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.path())
        .filter(|d| {
            let real = std::fs::canonicalize(d).unwrap_or_else(|_| d.clone());
            d.join("ark").is_file() && !used.contains(&real) && d.file_name().is_some_and(|n| n != ARK_VERSION)
        })
        .collect();
    out.sort();
    out
}

fn herdr_out(args: &[&str]) -> Option<std::process::Output> {
    Command::new(which("herdr")?).args(args).output().ok()
}

fn herdr_plugin(dest: &Path) {
    let plugins = herdr_out(&["plugin", "list", "--json"])
        .and_then(|o| json::parse(String::from_utf8_lossy(&o.stdout).trim()).ok()).unwrap_or(Value::Null);
    let list = plugins.get("result").get("plugins").arr().to_vec();
    let mine = list.iter().find(|p| p.get("plugin_id").str().or(p.get("id").str()) == Some("corral"));
    if mine.is_some_and(|p| p.get("plugin_root").str().map(PathBuf::from) == Some(dest.join("herdr"))) {
        return step(tr("herdr plugin, already linked", "plugin de herdr, ya enlazado"), State::Ok);
    }
    if mine.is_some() {
        herdr_out(&["plugin", "unlink", "corral"]);
    }
    match herdr_out(&["plugin", "link", &dest.join("herdr").to_string_lossy()]) {
        Some(o) if o.status.success() => step(tr("herdr plugin linked", "plugin de herdr enlazado"), State::Ok),
        Some(o) => step(&trf!("couldn't link the herdr plugin: {}", "no pude enlazar el plugin de herdr: {}", String::from_utf8_lossy(&o.stderr).trim()),
                        State::Warn),
        None => step(tr("couldn't link the herdr plugin", "no pude enlazar el plugin de herdr"), State::Warn),
    }
}

/// Where Corral's marked block of keys starts (today's marker or the older one).
fn keys_block_start(text: &str) -> Option<usize> {
    [KEYS_BEGIN, KEYS_BEGIN_OLD].iter().filter_map(|m| text.find(m)).min()
}

/// Text without Corral's marked blocks of keys.
fn without_keys_block(text: &str) -> String {
    let mut text = text.to_string();
    while let Some(a) = keys_block_start(&text) {
        let Some(b) = text[a..].find(KEYS_END).map(|i| a + i) else { break };
        let head = text[..a].trim_end_matches('\n');
        let tail = text[b + KEYS_END.len()..].trim_start_matches('\n');
        text = format!("{head}\n{tail}");
    }
    text
}

/// Bindings to renamed herdr actions, moved to the new names.
fn with_renamed_actions(text: &str) -> String {
    // A setting's options left the palette for the settings window: a binding of yours
    // to one opens the window, where that option is (after the old names became new ones).
    let renames = RENAMED_ACTIONS.iter().map(|(old, new)| (old.trim_matches('"').to_string(), new.trim_matches('"').to_string()))
        .chain(crate::settings::ids().map(|id| (format!("corral.{id}"), "corral.settings".to_string())));
    // Both of TOML's quotes: "corral.keys" and 'corral.keys'.
    renames.fold(text.to_string(), |t, (old, new)| {
        ['"', '\''].iter().fold(t, |t, q| t.replace(&format!("{q}{old}{q}"), &format!("{q}{new}{q}")))
    })
}

/// Corral's keys in herdr's config, between two markers. Keys the user already
/// has (Corral's or their own) are left alone; on an update only new ones are added.
fn herdr_keys(dest: &Path, done: &mut Value, saved: &mut Vec<String>) {
    let path = theme::herdr_config();
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let cut = without_keys_block(&text);
    let outside = with_renamed_actions(&cut);
    let example = dest.join("herdr/keys.example.toml");
    let Ok(current) = toml::parse(&outside) else {
        return step(&trf!("left {} alone: herdr can't read it; copy the shortcuts from {}",
                          "no toqué {}: herdr no lo puede leer; copia los atajos de {}", short(&path), short(&example)), State::Warn);
    };
    let mine = current.get("keys").get("command").arr().to_vec();
    let taken: Vec<&str> = mine.iter().filter_map(|k| k.get("key").str()).collect();
    let bound: Vec<&str> = mine.iter().filter_map(|k| k.get("command").str()).collect();
    let wanted = std::fs::read_to_string(&example).ok().and_then(|t| toml::parse(&t).ok()).unwrap_or(Value::Null);
    // Corral's shortcuts with the keys you changed (corral keys, Tab in the palette).
    let wanted: Vec<Value> = crate::shortcuts::apply_herdr(wanted.get("keys").get("command").arr().to_vec(), &crate::shortcuts::own_keys())
        .into_iter().filter(|k| !bound.contains(&k.get("command").str().unwrap_or(""))).collect();
    let skipped: Vec<String> = wanted.iter().filter_map(|k| k.get("key").str()).filter(|k| taken.contains(k)).map(String::from).collect();
    let adding: Vec<&Value> = wanted.iter().filter(|k| !taken.contains(&k.get("key").str().unwrap_or(""))).collect();
    let new_text = if adding.is_empty() {
        if outside.trim().is_empty() { String::new() } else { outside.trim_end_matches('\n').to_string() + "\n" }
    } else {
        let mut block = vec![String::new(), KEYS_BEGIN.to_string()];
        for k in &adding {
            block.push("[[keys.command]]".into());
            for f in ["key", "type", "command", "description"] {
                block.push(format!("{f} = {}", k.get(f).to_json()));
            }
            block.push(String::new());
        }
        *block.last_mut().expect("block") = KEYS_END.to_string();
        outside.trim_end_matches('\n').to_string() + "\n" + &block.join("\n") + "\n"
    };
    let block_before = keys_block_start(&text);
    if new_text == text || (adding.is_empty() && block_before.is_none() && outside == cut) {
        return step(tr("herdr shortcuts, already there", "atajos de herdr, ya estaban"), State::Ok);
    }
    if !path.exists() {
        done.set("herdr_created", true.into());
    }
    backup(&path, saved);
    if let Some(d) = path.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    if let Err(e) = theme::write_herdr(&new_text) {
        return step(&trf!("herdr rejected the shortcuts ({e}); I left its configuration as it was",
                          "herdr rechazó los atajos ({e}); dejé su configuración como estaba"), State::Warn);
    }
    let prefix = current.get("keys").get("prefix").str().unwrap_or("ctrl+b").to_string();
    let shown = |k: &str| k.replace("prefix+", &format!("{prefix} "));
    let before: Vec<String> = block_before.map(|a| with_renamed_actions(&text[a..]).lines()
        .filter_map(|l| l.strip_prefix("command = ")).map(String::from).collect()).unwrap_or_default();
    let new: Vec<String> = adding.iter().filter(|k| !before.contains(&k.get("command").to_json()))
        .filter_map(|k| k.get("key").str().map(shown)).collect();
    let mut keys = new.iter().take(3).cloned().collect::<Vec<_>>().join(", ");
    if new.len() > 3 {
        keys += tr(" and the rest", " y los demás");
    }
    let note = if skipped.is_empty() { String::new() } else {
        let used = skipped.iter().map(|k| shown(k)).collect::<Vec<_>>().join(", ");
        trf!(" (except {used}, which you already use: corral keys --change gives it another key)",
             " (salvo {used}, que ya usabas: corral keys --change le da otra tecla)")
    };
    if keys.is_empty() {
        step(&trf!("herdr shortcuts, updated{note}", "atajos de herdr, actualizados{note}"), State::Ok);
    } else {
        step(&trf!("herdr shortcuts: {keys}{note}", "atajos de herdr: {keys}{note}"), State::Ok);
    }
}

fn rprofile_step(dest: &Path, done: &mut Value, saved: &mut Vec<String>) {
    let path = rprofile();
    let line = format!("if (interactive()) try(source(\"{}\"))  {RPROFILE_MARK}", dest.join("r/corral.R").display());
    let mut lines: Vec<String> = std::fs::read_to_string(&path).unwrap_or_default().lines().map(String::from).collect();
    if lines.contains(&line) {
        return step(&trf!("{}, already loaded Corral", "{}, ya cargaba Corral", short(&path)), State::Ok);
    }
    let old: Vec<usize> = lines.iter().enumerate().filter(|(_, l)| l.contains("source(") && l.contains("/r/corral.R")).map(|(i, _)| i).collect();
    if !path.exists() {
        done.set("rprofile_created", true.into());
    }
    backup(&path, saved);
    if let Some(&first) = old.first() {
        lines[first] = line;
        for &i in old[1..].iter().rev() {
            lines.remove(i);
        }
    } else {
        lines.push(line);
    }
    match std::fs::write(&path, lines.join("\n") + "\n") {
        Ok(()) => step(&trf!("{} loads Corral (it only kicks in inside Corral's consoles)", "{} carga Corral (solo se activa en sus consolas)", short(&path)),
                       State::Ok),
        Err(e) => step(&format!("{}: {e}", short(&path)), State::Warn),
    }
}

fn combo(b: &Value) -> (String, Vec<String>) {
    let mut mods: Vec<String> = b.get("modifiers").arr().iter().filter_map(|m| m.str().map(String::from)).collect();
    mods.sort();
    (b.get("key").str().unwrap_or("").to_lowercase(), mods)
}

/// The user's settings with Corral's laid over them (Corral's keys replace the user's for the same key).
fn merge(user: &Value, ours: &Value) -> Value {
    let mut out = user.clone();
    let Value::Obj(items) = ours else { return out };
    for (k, v) in items {
        if k == "keybindings" {
            if let Value::Arr(mine) = v {
                let taken: Vec<_> = mine.iter().map(combo).collect();
                let mut list: Vec<Value> = user.get(k).arr().iter().filter(|b| !taken.contains(&combo(b))).cloned().collect();
                list.extend(mine.iter().cloned());
                out.set(k, Value::Arr(list));
                continue;
            }
        }
        if matches!(v, Value::Obj(_)) && matches!(user.get(k), Value::Obj(_)) {
            out.set(k, merge(user.get(k), v));
        } else {
            out.set(k, v.clone());
        }
    }
    out
}

fn add_unique(done: &mut Value, key: &str, items: impl IntoIterator<Item = Value>) {
    let mut list = done.get(key).arr().to_vec();
    for i in items {
        if !list.contains(&i) {
            list.push(i);
        }
    }
    done.set(key, Value::Arr(list));
}

fn fresh(dest: &Path, done: &mut Value, saved: &mut Vec<String>) {
    let cfg = fresh_dir().join("config.json");
    let Some(mut ours) = std::fs::read_to_string(dest.join("fresh/config.json")).ok().and_then(|t| json::parse(&t).ok()) else {
        return step(tr("couldn't find Corral's editor configuration", "no encontré la configuración del editor de Corral"), State::Warn);
    };
    // With the keys you changed (corral keys, Tab in the palette).
    let keys = crate::shortcuts::apply_editor(ours.get("keybindings").arr().to_vec(), &crate::shortcuts::own_keys());
    ours.set("keybindings", Value::Arr(keys));
    // R formats with Corral's own Air, so formatting doesn't change with an Air you update yourself.
    let air = env::corral_tool("air");
    if air.is_file() {
        set_formatter(&mut ours, &air.to_string_lossy());
    }
    if cfg.exists() {
        match std::fs::read_to_string(&cfg).ok().and_then(|t| json::parse(&t).ok()) {
            Some(user @ Value::Obj(_)) => {
                let taken: Vec<_> = ours.get("keybindings").arr().iter().map(combo).collect();
                let theirs: Vec<Value> = user.get("keybindings").arr().iter()
                    .filter(|b| taken.contains(&combo(b)) && !ours.get("keybindings").arr().contains(b)).cloned().collect();
                add_unique(done, "fresh_keys_user", theirs);
                let added: Vec<Value> = ours.get("keybindings").arr().iter().filter(|b| !user.get("keybindings").arr().contains(b)).cloned().collect();
                add_unique(done, "fresh_keys_corral", added);
                // Corral's explorer width is where it starts: one you set stays.
                if !user.get("file_explorer").get("width").is_null() {
                    let mut explorer = ours.get("file_explorer").clone();
                    explorer.remove("width");
                    ours.set("file_explorer", explorer);
                }
                keep_status_bar(&user, &mut ours);
                let merged = merge(&user, &ours);
                if merged != user {
                    backup(&cfg, saved);
                    let _ = std::fs::write(&cfg, merged.to_json_pretty(2));
                }
                step(tr("editor configuration (Fresh), merged with yours", "configuración del editor (Fresh), unida a la tuya"), State::Ok);
            }
            _ => step(&trf!("left {} alone: it isn't valid JSON; compare it with {}", "no toqué {}: no es JSON válido; compara con {}",
                            short(&cfg), short(&dest.join("fresh/config.json"))), State::Warn),
        }
    } else {
        let _ = std::fs::create_dir_all(fresh_dir());
        let _ = std::fs::write(&cfg, ours.to_json_pretty(2));
        add_unique(done, "fresh_keys_corral", ours.get("keybindings").arr().to_vec());
        done.set("fresh_created", true.into());
        step(tr("editor configuration (Fresh)", "configuración del editor (Fresh)"), State::Ok);
    }
    let _ = link(&dest.join("fresh/plugins/corral.ts"), &fresh_dir().join("plugins/corral.ts"));
}

/// A status-bar element without its braces: Fresh reads "{cursor}" and "cursor" alike.
fn bar_name(v: &Value) -> Option<&str> {
    let s = v.str()?;
    Some(s.strip_prefix('{').and_then(|s| s.strip_suffix('}')).unwrap_or(s))
}

/// Whether a status-bar list has this element, written with braces or without.
fn bar_has(list: &[Value], v: &Value) -> bool {
    bar_name(v).is_some_and(|name| list.iter().any(|x| bar_name(x) == Some(name)))
}

/// One of Corral's buttons in Fresh's status bar ({corral:run}, …).
fn corral_button(v: &Value) -> bool {
    bar_name(v).is_some_and(|s| s.starts_with("corral:"))
}

/// The editor's status bar, when you set its lists yourself: yours stay, with Corral's
/// buttons ({corral:run}, …) added, each before the element it comes before in Corral's
/// list (the end, without it), and those Corral no longer has taken out. A button you
/// moved to the other side stays there. Without lists of your own, Corral's apply.
fn keep_status_bar(user: &Value, ours: &mut Value) {
    let mut bar = ours.get("editor").get("status_bar").clone();
    if !matches!(bar, Value::Obj(_)) {
        return;
    }
    let sides = ["left", "right"];
    let theirs = user.get("editor").get("status_bar");
    let buttons: Vec<Value> = sides.iter().flat_map(|s| bar.get(s).arr().to_vec()).filter(corral_button).collect();
    let placed: Vec<Value> = sides.iter().flat_map(|s| theirs.get(s).arr().to_vec()).filter(|v| bar_has(&buttons, v)).collect();
    for side in sides {
        let corral = bar.get(side).arr().to_vec();
        let list: Vec<Value> = match theirs.get(side) {
            Value::Arr(yours) => {
                let mut list: Vec<Value> = yours.iter().filter(|v| !corral_button(v) || bar_has(&buttons, v)).cloned().collect();
                for (i, item) in corral.iter().enumerate() {
                    if !corral_button(item) || bar_has(&placed, item) || bar_has(&list, item) {
                        continue;
                    }
                    let at = corral[i + 1..].iter()
                        .find_map(|next| list.iter().position(|x| bar_name(x).is_some() && bar_name(x) == bar_name(next)))
                        .unwrap_or(list.len());
                    list.insert(at, item.clone());
                }
                list
            }
            // Corral's list, without the buttons you put on the other side.
            _ if corral.iter().any(|v| bar_has(&placed, v)) => corral.iter().filter(|v| !bar_has(&placed, v)).cloned().collect(),
            _ => continue,
        };
        bar.set(side, Value::Arr(list));
    }
    let mut editor = ours.get("editor").clone();
    editor.set("status_bar", bar);
    ours.set("editor", editor);
}

/// Corral's buttons out of the editor's status bar, on uninstalling: the rest of your lists stays.
fn drop_status_bar_buttons(cfg: &mut Value) {
    let mut bar = cfg.get("editor").get("status_bar").clone();
    if !matches!(bar, Value::Obj(_)) {
        return;
    }
    for side in ["left", "right"] {
        if let Value::Arr(list) = bar.get(side) {
            let kept: Vec<Value> = list.iter().filter(|v| !corral_button(v)).cloned().collect();
            bar.set(side, Value::Arr(kept));
        }
    }
    let mut editor = cfg.get("editor").clone();
    editor.set("status_bar", bar);
    cfg.set("editor", editor);
}

/// R's formatter command in a Fresh configuration (languages.r.formatter.command).
fn set_formatter(cfg: &mut Value, command: &str) {
    let mut languages = cfg.get("languages").clone();
    let mut r = languages.get("r").clone();
    let mut formatter = r.get("formatter").clone();
    if !matches!(formatter, Value::Obj(_)) {
        return;
    }
    formatter.set("command", command.into());
    r.set("formatter", formatter);
    languages.set("r", r);
    cfg.set("languages", languages);
}

/// The links an older Corral made under the skill's old name, in the places agents read.
fn old_skill_links() -> Vec<PathBuf> {
    old_skill_links_in(&[env::home().join(".agents/skills"), claude_dir().join("skills"), gemini_dir().join("skills")])
}

/// In these folders: links (never a folder of yours) that lead to a skills/corral-r folder.
fn old_skill_links_in(dirs: &[PathBuf]) -> Vec<PathBuf> {
    dirs.iter().map(|dir| dir.join(OLD_SKILL))
        .filter(|at| at.is_symlink() && std::fs::read_link(at).is_ok_and(|t| t.ends_with(Path::new("skills").join(OLD_SKILL))))
        .collect()
}

/// Corral's skill (the Agent Skills standard) where agents look for skills.
fn skill(dest: &Path) {
    let source = dest.join("skills").join(SKILL);
    // The old name goes, so agents don't see Corral's skill twice.
    for old in old_skill_links() {
        if std::fs::remove_file(&old).is_ok() {
            step(&trf!("{}: the skill's old name, taken away (now {SKILL})", "{}: el nombre antiguo de la skill, quitado (ahora {SKILL})", short(&old)), State::Ok);
        }
    }
    for (at, shown) in skill_places() {
        if at.exists() && !at.is_symlink() {
            step(&trf!("left your {} alone; Corral's skill is in {}", "dejé tu {}; la skill de Corral está en {}", short(&at), short(&source)), State::Warn);
            continue;
        }
        match link(&source, &at) {
            Ok(()) => step(&trf!("Corral's skill in {shown}", "skill de Corral en {shown}"), State::Ok),
            Err(e) => step(&e, State::Warn),
        }
    }
}

/// The command Corral's start hook runs. The three agents run it in a shell; quiet and
/// never failing, so that a Corral without `--agent-start` (an earlier version put back
/// with `corral update --previous`) or no Corral at all adds nothing to the agent's start.
fn hook_command() -> String {
    format!("{} context --agent-start 2>/dev/null || true", env::sh_quote(&bin().join("corral").to_string_lossy()))
}

/// Whether a hook is Corral's start hook, from this install or an earlier one: exactly a
/// command Corral writes (hook_command, with or without its quiet ending), a `corral`
/// binary as sh_quote gives its path, then ` context --agent-start`. A hook of yours that
/// only mentions it (`echo 'run corral context --agent-start'; setup.sh`) isn't.
fn is_start_hook(h: &Value) -> bool {
    let Some(c) = h.get("command").str().map(str::trim) else { return false };
    let c = c.strip_suffix("2>/dev/null || true").map(str::trim_end).unwrap_or(c);
    let Some(bin) = c.strip_suffix(" context --agent-start") else { return false };
    let path = match bin.strip_prefix('\'').and_then(|b| b.strip_suffix('\'')) {
        // Quoted as sh_quote quotes: a quote inside only as '"'"'.
        Some(inner) if !inner.replace("'\"'\"'", "").contains('\'') => inner.replace("'\"'\"'", "'"),
        Some(_) => return false,
        None if bin.chars().all(|c| c.is_ascii_alphanumeric() || "@%+=:,./_-".contains(c)) => bin.to_string(),
        None => return false,
    };
    path == "corral" || path.ends_with("/corral")
}

/// The command Corral's start hook runs in Antigravity, which reads another JSON.
fn agy_hook_command() -> String {
    hook_command().replace(" --agent-start ", " --agent-start agy ")
}

/// Whether a hook is one of Corral's in Antigravity, from this install or an earlier one.
fn is_agy_hook(h: &Value) -> bool {
    if is_turn_hook(h) {
        return true;
    }
    let Some(c) = h.get("command").str().map(str::trim) else { return false };
    let c = c.strip_suffix("2>/dev/null || true").map(str::trim_end).unwrap_or(c);
    c.strip_suffix(" agy").is_some_and(|c| is_start_hook(&json::obj(vec![("command", c.into())])))
}

/// Antigravity's hooks file `cfg` with Corral's start hook and its end-of-turn one, under
/// the name `corral`; an older one goes, one already as it should be stays where it is, also
/// turned off (`enabled`). None when its shape has no room for them.
fn with_agy_hooks(cfg: &Value) -> Option<Value> {
    let Value::Obj(_) = cfg else { return None };
    let wanted = [("SessionStart", agy_hook_command(), 10), ("Stop", turn_hook_command(ANTIGRAVITY), TURN_HOOK_SECONDS)];
    let runs = |h: &Value, command: &str| h.get("command").str() == Some(command);
    let mut out = without_agy_hooks(cfg, |h| is_agy_hook(h) && !wanted.iter().any(|(_, command, _)| runs(h, command)));
    for (event, command, timeout) in &wanted {
        if matches!(&out, Value::Obj(named) if named.iter().any(|(_, hook)| hook.get(event).arr().iter().any(|h| runs(h, command)))) {
            continue;
        }
        let mut hook = match out.get("corral") {
            // Older ones of Corral's that you turned off were all it held: the new ones stay off.
            Value::Null => match cfg.get("corral").get("enabled") {
                Value::Null => Value::obj(),
                enabled => json::obj(vec![("enabled", enabled.clone())]),
            },
            v @ Value::Obj(_) => v.clone(),
            _ => return None,
        };
        let mut list = match hook.get(event) {
            Value::Null => Vec::new(),
            Value::Arr(list) => list.clone(),
            _ => return None,
        };
        list.push(json::obj(vec![("type", "command".into()), ("command", command.as_str().into()), ("timeout", (*timeout as f64).into())]));
        hook.set(event, Value::Arr(list));
        out.set("corral", hook);
    }
    Some(out)
}

/// `cfg` without the hooks of Antigravity's that `drop` picks, at a session's start or a
/// turn's end. A named hook they leave with no event goes; everything else stays as it was.
fn without_agy_hooks(cfg: &Value, drop: impl Fn(&Value) -> bool) -> Value {
    let Value::Obj(named) = cfg else { return cfg.clone() };
    let mut out = cfg.clone();
    for (name, hook) in named {
        let mut left = hook.clone();
        for event in ["SessionStart", "Stop"] {
            let list = hook.get(event).arr();
            if !list.iter().any(&drop) {
                continue;
            }
            let rest: Vec<Value> = list.iter().filter(|h| !drop(h)).cloned().collect();
            if rest.is_empty() {
                left.remove(event);
            } else {
                left.set(event, Value::Arr(rest));
            }
        }
        if &left == hook {
            continue;
        }
        if matches!(&left, Value::Obj(items) if items.iter().all(|(k, _)| k == "enabled")) {
            out.remove(name);
        } else {
            out.set(name, left);
        }
    }
    out
}

/// Whether `cfg` has a shape Corral can add its hooks to without losing anything: no
/// hooks yet, or hooks as an object whose SessionStart, Stop and AfterAgent, where there,
/// are lists.
fn hooks_shape_ok(cfg: &Value) -> bool {
    matches!(cfg, Value::Obj(_))
        && (cfg.get("hooks").is_null() || matches!(cfg.get("hooks"), Value::Obj(_)))
        && ["SessionStart", "Stop", "AfterAgent", "PreToolUse", "BeforeTool"].iter().all(|e| cfg.get("hooks").get(e).is_null() || matches!(cfg.get("hooks").get(e), Value::Arr(_)))
}

/// The event at the end of an agent's turn, as each one names it.
fn turn_event(agent: &str) -> &'static str {
    if agent == "Gemini CLI" { "AfterAgent" } else { "Stop" }
}

/// The command Corral's end-of-turn hook runs: `corral _turn-review` for the agent, quiet
/// when Corral is gone (crate::turn).
fn turn_hook_command(agent: &str) -> String {
    let word = match agent { "Codex" => "codex", "Gemini CLI" => "gemini", ANTIGRAVITY => "agy", _ => "claude" };
    format!("{} _turn-review {word} 2>/dev/null || true", env::sh_quote(&bin().join("corral").to_string_lossy()))
}

/// Whether a hook is Corral's end-of-turn hook, from this install or an earlier one: a
/// `corral` binary as sh_quote gives its path, then ` _turn-review` and the agent's name.
fn is_turn_hook(h: &Value) -> bool {
    let Some(c) = h.get("command").str().map(str::trim) else { return false };
    let c = c.strip_suffix("2>/dev/null || true").map(str::trim_end).unwrap_or(c);
    let Some((bin, agent)) = c.rsplit_once(" _turn-review ") else { return false };
    if !matches!(agent, "claude" | "codex" | "gemini" | "agy") {
        return false;
    }
    is_start_hook(&json::obj(vec![("command", format!("{bin} context --agent-start").into())]))
}

/// `cfg` with Corral's end-of-turn hook for `agent` too, in a group of its own, with time
/// for a review (seconds in Claude Code and Codex, milliseconds in Gemini CLI); an older
/// one goes, one already as it should be stays where it is.
fn with_turn_hook(cfg: &Value, agent: &str) -> Value {
    let event = turn_event(agent);
    let command = turn_hook_command(agent);
    let ours = |h: &Value| h.get("command").str() == Some(command.as_str());
    let clean = without_hooks_in(cfg, event, |h| is_turn_hook(h) && !ours(h));
    if clean.get("hooks").get(event).arr().iter().flat_map(|g| g.get("hooks").arr().iter()).any(ours) {
        return clean;
    }
    let timeout = if agent == "Gemini CLI" { TURN_HOOK_SECONDS * 1000 } else { TURN_HOOK_SECONDS };
    let mut hook = vec![("type", "command".into()), ("command", command.as_str().into()), ("timeout", (timeout as f64).into())];
    if agent == "Gemini CLI" {
        hook.insert(0, ("name", "corral-turn-review".into()));
    }
    let group = json::obj(vec![("hooks", Value::Arr(vec![json::obj(hook)]))]);
    let mut out = clean;
    let mut hooks = match out.get("hooks") {
        v @ Value::Obj(_) => v.clone(),
        _ => Value::obj(),
    };
    let mut list = hooks.get(event).arr().to_vec();
    list.push(group);
    hooks.set(event, Value::Arr(list));
    out.set("hooks", hooks);
    out
}

/// The event before an agent's tool runs, as each one names it, and the name its shell
/// tool has there (crate::gate).
fn gate_event(agent: &str) -> (&'static str, &'static str) {
    if agent == "Gemini CLI" { ("BeforeTool", "run_shell_command") } else { ("PreToolUse", "Bash") }
}

/// The command Corral's hook before a shell command runs: `corral _shell-check` for the
/// agent, quiet when Corral is gone, which then lets every command run.
fn gate_hook_command(agent: &str) -> String {
    let word = match agent { "Codex" => "codex", "Gemini CLI" => "gemini", _ => "claude" };
    format!("{} _shell-check {word} 2>/dev/null || true", env::sh_quote(&bin().join("corral").to_string_lossy()))
}

/// Whether a hook is Corral's hook before a shell command, from this install or an earlier
/// one: a `corral` binary as sh_quote gives its path, then ` _shell-check` and the agent.
fn is_gate_hook(h: &Value) -> bool {
    let Some(c) = h.get("command").str().map(str::trim) else { return false };
    let c = c.strip_suffix("2>/dev/null || true").map(str::trim_end).unwrap_or(c);
    let Some((bin, agent)) = c.rsplit_once(" _shell-check ") else { return false };
    if !matches!(agent, "claude" | "codex" | "gemini") {
        return false;
    }
    is_start_hook(&json::obj(vec![("command", format!("{bin} context --agent-start").into())]))
}

/// How long the hook before a shell command may take: the popup's wait (300 s) and the rest.
const GATE_HOOK_SECONDS: u64 = 330;

/// `cfg` with Corral's hook before `agent`'s shell commands, in a group of its own that
/// matches only its shell tool; an older one goes, one already as it should be stays.
fn with_gate_hook(cfg: &Value, agent: &str) -> Value {
    let (event, matcher) = gate_event(agent);
    let command = gate_hook_command(agent);
    let ours = |h: &Value| h.get("command").str() == Some(command.as_str());
    let clean = without_hooks_in(cfg, event, |h| is_gate_hook(h) && !ours(h));
    if clean.get("hooks").get(event).arr().iter().flat_map(|g| g.get("hooks").arr().iter()).any(ours) {
        return clean;
    }
    let timeout = if agent == "Gemini CLI" { GATE_HOOK_SECONDS * 1000 } else { GATE_HOOK_SECONDS };
    let mut hook = vec![("type", "command".into()), ("command", command.as_str().into()), ("timeout", (timeout as f64).into())];
    if agent == "Gemini CLI" {
        hook.insert(0, ("name", "corral-shell-check".into()));
    }
    let group = json::obj(vec![("matcher", matcher.into()), ("hooks", Value::Arr(vec![json::obj(hook)]))]);
    let mut out = clean;
    let mut hooks = match out.get("hooks") {
        v @ Value::Obj(_) => v.clone(),
        _ => Value::obj(),
    };
    let mut list = hooks.get(event).arr().to_vec();
    list.push(group);
    hooks.set(event, Value::Arr(list));
    out.set("hooks", hooks);
    out
}

/// What gives Claude Code its task list on every model. Since 2.1.233 it leaves the list
/// out on the newer ones unless this is set, so its pane doesn't say what is done and what
/// is left; Codex, Antigravity, Gemini CLI and opencode have theirs without asking.
const TASK_LIST: &str = "CLAUDE_CODE_ENABLE_TODO_TOOLS";

/// `cfg` with Claude Code's task list on, in its `env`, where it reaches a session however
/// it starts (herdr resumes them by itself). A value of yours stays: `0` keeps it off.
fn with_task_list(cfg: &Value, agent: &str) -> Value {
    let mut out = cfg.clone();
    let mut vars = match cfg.get("env") {
        Value::Null => Value::obj(),
        v @ Value::Obj(_) => v.clone(),
        _ => return out,
    };
    if agent == "Claude Code" && vars.get(TASK_LIST).is_null() {
        vars.set(TASK_LIST, "1".into());
        out.set("env", vars);
    }
    out
}

/// `cfg` without what with_task_list added; an `env` left empty goes.
fn without_task_list(cfg: &Value) -> Value {
    let mut out = cfg.clone();
    let mut vars = cfg.get("env").clone();
    if vars.get(TASK_LIST).str() == Some("1") {
        vars.remove(TASK_LIST);
        if matches!(&vars, Value::Obj(items) if items.is_empty()) {
            out.remove("env");
        } else {
            out.set("env", vars);
        }
    }
    out
}

/// The agents whose files hold Corral's end-of-turn hook, and opencode when Corral's plugin
/// is linked: where `corral doctor` says the review of a turn runs.
pub(crate) fn turn_hooked() -> Vec<&'static str> {
    let mut out: Vec<&'static str> = hook_places().into_iter().filter(|(p, agent)| {
        std::fs::read_to_string(p).ok().and_then(|t| json::parse(&t).ok()).is_some_and(|cfg| {
            match &cfg {
                Value::Obj(named) if *agent == ANTIGRAVITY => named.iter().any(|(_, hook)| hook.get("enabled") != &Value::Bool(false) && hook.get(turn_event(agent)).arr().iter().any(is_turn_hook)),
                _ => cfg.get("hooks").get(turn_event(agent)).arr().iter().flat_map(|g| g.get("hooks").arr().iter()).any(is_turn_hook),
            }
        })
    }).map(|(_, agent)| agent).collect();
    if opencode_plugin().is_some_and(|at| is_corral_opencode_link(&at)) {
        out.push("opencode");
    }
    out
}

/// How long an end-of-turn hook may take: a review's one answer (300 s) and the rest.
const TURN_HOOK_SECONDS: u64 = 360;

/// `cfg` without Corral's hooks: the start hook, in either shape, the end-of-turn one and
/// the one before a shell command.
fn without_corral_hooks(cfg: &Value) -> Value {
    let c = ["Stop", "AfterAgent"].iter().fold(without_start_hook(&without_agy_hooks(cfg, is_agy_hook)), |c, e| without_hooks_in(&c, e, is_turn_hook));
    ["PreToolUse", "BeforeTool"].iter().fold(c, |c, e| without_hooks_in(&c, e, is_gate_hook))
}

/// `cfg` with Corral's start hook running `command` in hooks.SessionStart, in a group of
/// its own with no matcher (every start the agent reports), and no older one. A hook that
/// already runs `command` stays where it is, as it is (in a group you made, with your
/// matcher): only older ones go, and with none, `cfg` is unchanged. `named` gives a new
/// one a name (Gemini CLI lists hooks by name to turn them off).
fn with_start_hook(cfg: &Value, command: &str, named: bool) -> Value {
    let ours = |h: &Value| h.get("command").str() == Some(command);
    if cfg.get("hooks").get("SessionStart").arr().iter().flat_map(|g| g.get("hooks").arr().iter()).any(ours) {
        return without_hooks(cfg, |h| is_start_hook(h) && !ours(h));
    }
    let mut hook = vec![("type", "command".into()), ("command", command.into())];
    if named {
        hook.insert(0, ("name", "corral".into()));
    }
    let group = json::obj(vec![("hooks", Value::Arr(vec![json::obj(hook)]))]);
    let mut out = without_start_hook(cfg);
    let mut hooks = match out.get("hooks") {
        v @ Value::Obj(_) => v.clone(),
        _ => Value::obj(),
    };
    let mut list = hooks.get("SessionStart").arr().to_vec();
    list.push(group);
    hooks.set("SessionStart", Value::Arr(list));
    out.set("hooks", hooks);
    out
}

/// `cfg` without Corral's start hook: a group left with no hooks goes, and so do a
/// SessionStart and a hooks left empty. Everything else stays as it was.
fn without_start_hook(cfg: &Value) -> Value {
    without_hooks(cfg, is_start_hook)
}

/// `cfg` without the SessionStart hooks `drop` picks, as without_start_hook says.
fn without_hooks(cfg: &Value, drop: impl Fn(&Value) -> bool) -> Value {
    without_hooks_in(cfg, "SessionStart", drop)
}

/// `cfg` without the hooks of `event` that `drop` picks.
fn without_hooks_in(cfg: &Value, event: &str, drop: impl Fn(&Value) -> bool) -> Value {
    let mut out = cfg.clone();
    let Value::Arr(groups) = cfg.get("hooks").get(event) else { return out };
    if !groups.iter().any(|g| g.get("hooks").arr().iter().any(&drop)) {
        return out;
    }
    let kept: Vec<Value> = groups.iter().filter_map(|g| {
        let list = g.get("hooks").arr();
        if !list.iter().any(&drop) {
            return Some(g.clone());
        }
        let rest: Vec<Value> = list.iter().filter(|h| !drop(h)).cloned().collect();
        (!rest.is_empty()).then(|| {
            let mut g = g.clone();
            g.set("hooks", Value::Arr(rest));
            g
        })
    }).collect();
    let mut hooks = cfg.get("hooks").clone();
    if kept.is_empty() {
        hooks.remove(event);
    } else {
        hooks.set(event, Value::Arr(kept));
    }
    if matches!(&hooks, Value::Obj(items) if items.is_empty()) {
        out.remove("hooks");
    } else {
        out.set("hooks", hooks);
    }
    out
}

/// Codex warns at its start when one place declares hooks in both hooks.json and
/// config.toml: with hooks already in config.toml, Corral leaves hooks.json alone.
fn codex_hooks_in_toml() -> bool {
    std::fs::read_to_string(codex_dir().join("config.toml")).is_ok_and(|t| toml_has_hooks(&t))
}

/// Whether TOML text declares `hooks` at its root, in any of the forms TOML allows: a
/// table (`[hooks]`, `[ hooks ]`, `[hooks.SessionStart]`, `[[hooks.SessionStart]]`, with
/// the key quoted or not), or a key before the first table (`hooks = {…}`,
/// `hooks.SessionStart = […]`). Read by lines, as Corral reads no TOML otherwise; a
/// multi-line string with such a line in it counts too, which only leaves hooks.json alone.
fn toml_has_hooks(text: &str) -> bool {
    let names_hooks = |s: &str, after: &[char]| {
        let s = s.trim_start().trim_start_matches(['"', '\'']);
        s.strip_prefix("hooks").is_some_and(|rest| rest.trim_start_matches(['"', '\'']).trim_start().starts_with(after))
    };
    let mut root = true;
    for line in text.lines().map(str::trim) {
        if let Some(table) = line.strip_prefix('[') {
            if names_hooks(table.trim_start_matches('['), &[']', '.']) {
                return true;
            }
            root = false;
        } else if root && names_hooks(line, &['=', '.']) {
            return true;
        }
    }
    false
}

/// Writes an agent's settings file whole, or leaves it as it was: the new text goes to a
/// file next to it, then takes its place in one step, with the mode the file had (a new
/// one, readable only by you). A symlink stays a symlink: what it points to is replaced.
/// `read`: the text the change was made from, so an edit made meanwhile (the agent saving
/// a setting) isn't written over, short of one in the instant before the rename.
pub(crate) fn write_settings(path: &Path, read: Option<&str>, body: &str) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let target = if std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        std::fs::canonicalize(path).map_err(|e| e.to_string())?
    } else {
        path.to_path_buf()
    };
    let mode = std::fs::metadata(&target).map(|m| m.permissions().mode() & 0o7777).unwrap_or(0o600);
    let name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    // A name of this run's own, made new: another install at the same moment never shares it.
    let tmp = target.with_file_name(format!(".{name}.corral-{}-{}", std::process::id(), env::random_hex(3)));
    let mut file = std::fs::OpenOptions::new().create_new(true).write(true).mode(mode).open(&tmp).map_err(|e| e.to_string())?;
    let staged = file.write_all(body.as_bytes()).and_then(|_| file.sync_all())
        .and_then(|_| std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(mode)));
    drop(file);
    // Ready before the last look, so only the rename is left after it: a save the agent
    // makes in that instant can still be lost, but not one made while this was written.
    let unchanged = read.is_none_or(|before| std::fs::read_to_string(&target).ok().as_deref() == Some(before));
    let done = match staged {
        Err(e) => Err(e.to_string()),
        Ok(()) if !unchanged => Err(tr("it changed while Corral was writing it; run corral install again", "cambió mientras Corral lo escribía; vuelve a ejecutar corral install").into()),
        Ok(()) => std::fs::rename(&tmp, &target).map_err(|e| e.to_string()),
    };
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    done
}

/// Corral's start hook in each agent that has one, so that an agent started (or resumed,
/// cleared, compacted) in a herdr workspace with Corral's panes knows the user's live
/// session is there: its own context shows it the folder, not herdr's variables. A file
/// that isn't JSON (Gemini CLI's may have comments) or holds hooks in another shape is left
/// alone, with the line to add; Codex runs a new hook only once you trust it in /hooks.
/// Antigravity gets the ones at its start and at its turns' end: Corral doesn't ask yet
/// before what it runs in its own shell.
fn agent_hooks(before: &Value, done: &mut Value, saved: &mut Vec<String>) {
    let command = hook_command();
    // What to add by hand where Corral can't: the hooks, and Claude Code's task list.
    let by_hand = |agent: &str| if agent == ANTIGRAVITY {
        trf!("a SessionStart hook that runs {}, and a {} hook that runs {}", "un hook SessionStart que ejecute {}, y un hook {} que ejecute {}",
             agy_hook_command(), turn_event(agent), turn_hook_command(agent))
    } else {
        (if agent == "Claude Code" { format!("\"env\": {{\"{TASK_LIST}\": \"1\"}}, ") } else { String::new() }) + &trf!("a SessionStart hook that runs {command}, a {} hook that runs {}, and a {} hook for {} that runs {}",
                                     "un hook SessionStart que ejecute {command}, un hook {} que ejecute {}, y un hook {} para {} que ejecute {}",
                                     turn_event(agent), turn_hook_command(agent), gate_event(agent).0, gate_event(agent).1, gate_hook_command(agent))
    };
    let mut placed: Vec<Value> = Vec::new();
    let mut created: Vec<Value> = before.get("hooks_created").arr().to_vec();
    // Where Corral turned the task list on: uninstalling turns it off only there.
    let mut task_lists: Vec<Value> = before.get("task_lists").arr().to_vec();
    for (cfg_path, agent) in hook_places() {
        let at = short(&cfg_path);
        if agent == "Codex" && codex_hooks_in_toml() {
            step(&trf!("Codex: its hooks are in config.toml, so I left them alone; add there {}", "Codex: sus hooks están en config.toml, así que no los toqué; agrega ahí {}", by_hand(agent)), State::Warn);
            continue;
        }
        // At its start, at the end of each turn (crate::turn), and before each shell
        // command, which asks when it runs R or Python code that asks (crate::gate).
        let add = |cfg: &Value| if agent == ANTIGRAVITY {
            with_agy_hooks(cfg)
        } else {
            hooks_shape_ok(cfg).then(|| with_gate_hook(&with_turn_hook(&with_start_hook(cfg, &command, agent == "Gemini CLI"), agent), agent))
        };
        let exists = cfg_path.exists();
        let text = if exists { std::fs::read_to_string(&cfg_path).ok() } else { None };
        // An empty file, as Antigravity leaves some of its own, holds nothing to lose.
        let blank = text.as_deref().is_some_and(|t| t.trim().is_empty());
        let cfg = if exists && !blank { text.as_deref().and_then(|t| json::parse(t).ok()) } else { Some(Value::obj()) };
        let (cfg, hooked) = match cfg.and_then(|cfg| add(&cfg).map(|hooked| (cfg, hooked))) {
            Some(both) => both,
            None => {
                step(&trf!("{agent}: left {at} alone (not plain JSON, or hooks in another shape); add {}", "{agent}: no toqué {at} (no es JSON simple, o tiene hooks de otra forma); agrega {}", by_hand(agent)), State::Warn);
                continue;
            }
        };
        let new = with_task_list(&hooked, agent);
        let path = Value::from(cfg_path.to_string_lossy().as_ref());
        // One you changed or took out is yours from then on, whatever it says later.
        if cfg.get("env").get(TASK_LIST).str() != Some("1") {
            task_lists.retain(|p| p != &path);
        }
        if new != cfg {
            if exists && !backup(&cfg_path, saved) {
                step(&trf!("{agent}: left {at} alone, since I couldn't keep a copy of it next to it; add {}", "{agent}: no toqué {at}, porque no pude guardar una copia junto a él; agrega {}", by_hand(agent)), State::Warn);
                continue;
            }
            if let Some(dir) = cfg_path.parent().filter(|_| !exists) {
                let _ = std::fs::create_dir_all(dir);
            }
            if let Err(e) = write_settings(&cfg_path, text.as_deref(), &(new.to_json_pretty(2) + "\n")) {
                step(&format!("{at}: {e}"), State::Warn);
                continue;
            }
            if !exists && !created.contains(&path) {
                created.push(path.clone());
            }
            if new != hooked && !task_lists.contains(&path) {
                task_lists.push(path.clone());
            }
        }
        placed.push(path);
        let told = if agent == "Codex" {
            trf!("Codex: told at its start when Corral is open, each turn reviewed at its end when needed, and asked before R or Python of its own that is high risk (hooks in {at}; trust them once in Codex with /hooks)",
                 "Codex: avisado al arrancar cuando Corral está abierto, cada turno revisado al terminar cuando hace falta, y se te pregunta antes de su propio R o Python de alto riesgo (hooks en {at}; confía en ellos una vez en Codex con /hooks)")
        } else if agent == ANTIGRAVITY {
            trf!("{agent}: told at its start when Corral is open, and each turn reviewed at its end when needed (hooks in {at})",
                 "{agent}: avisado al arrancar cuando Corral está abierto, y cada turno revisado al terminar cuando hace falta (hooks en {at})")
        } else {
            trf!("{agent}: told at its start when Corral is open, each turn reviewed at its end when needed, and asked before R or Python of its own that is high risk (hooks in {at})",
                 "{agent}: avisado al arrancar cuando Corral está abierto, cada turno revisado al terminar cuando hace falta, y se te pregunta antes de su propio R o Python de alto riesgo (hooks en {at})")
        };
        step(&told, State::Ok);
    }
    // Places from before that this machine still has, so uninstalling finds them all.
    for p in before.get("agent_hooks").arr() {
        if !placed.contains(p) && p.str().is_some_and(|f| Path::new(f).exists()) {
            placed.push(p.clone());
        }
    }
    done.set("agent_hooks", Value::Arr(placed));
    done.set("hooks_created", Value::Arr(created));
    done.set("task_lists", Value::Arr(task_lists));
}

/// Corral's start hook in opencode: its plugin, linked into opencode's plugins folder.
/// opencode has no hook at a session's start, so the plugin asks `corral context
/// --agent-start` at its first request and adds the answer to its system prompt. A file
/// of yours with that name is left alone.
fn opencode_hook(dest: &Path, before: &Value, done: &mut Value) {
    // Where it went before, for uninstall to find it even if XDG_CONFIG_HOME changed since.
    done.set("opencode_plugins", opencode_places(before, None));
    let Some(at) = opencode_plugin() else { return };
    let src = dest.join("opencode/plugins/corral.js");
    match link_opencode_plugin(&src, &at) {
        Some(Ok(())) => {
            done.set("opencode_plugins", opencode_places(before, Some(&at)));
            step(&trf!("opencode: told at its start when Corral is open (a plugin in {})",
                                   "opencode: avisado al arrancar cuando Corral está abierto (un plugin en {})", short(&at)), State::Ok)
        }
        Some(Err(e)) => step(&e, State::Warn),
        None => step(&trf!("opencode: left {} alone, a file of yours; to tell it when Corral is open, link it to {}",
                           "opencode: no toqué {}, un archivo tuyo; para avisarle cuando Corral está abierto, enlázalo a {}",
                           short(&at), short(&src)), State::Warn),
    }
}

/// Where Corral's opencode plugin is linked, for the install record: the places an
/// earlier install recorded that still hold a link of Corral's, and `now` if it was just
/// linked there. Uninstall takes the link out of each.
fn opencode_places(before: &Value, now: Option<&Path>) -> Value {
    let mut out: Vec<String> = before.get("opencode_plugins").arr().iter().filter_map(|p| p.str())
        .filter(|p| is_corral_opencode_link(Path::new(p))).map(String::from).collect();
    if let Some(at) = now.map(|a| a.to_string_lossy().to_string()) {
        if !out.contains(&at) {
            out.push(at);
        }
    }
    Value::Arr(out.into_iter().map(Value::from).collect())
}

/// Link Corral's opencode plugin `src` at `at` when nothing is there or a link of
/// Corral's is (from this copy or another); None leaves a file of yours alone.
fn link_opencode_plugin(src: &Path, at: &Path) -> Option<Result<(), String>> {
    (std::fs::symlink_metadata(at).is_err() || is_corral_opencode_link(at)).then(|| link(src, at))
}

/// Whether `at` is a link Corral made to its opencode plugin: one to a copy of Corral's
/// `opencode/plugins/corral.js`, even if that copy is gone. Installing replaces only
/// such a link, and uninstalling takes out only such a link.
fn is_corral_opencode_link(at: &Path) -> bool {
    at.is_symlink() && std::fs::read_link(at).is_ok_and(|t| t.ends_with("opencode/plugins/corral.js"))
}

/// Take Corral's start hook out of each agent's file it went in; a file Corral created
/// for it, left empty, goes.
fn remove_agent_hooks(done: &Value, saved: &mut Vec<String>) {
    let created: Vec<&str> = done.get("hooks_created").arr().iter().filter_map(|v| v.str()).collect();
    let mut places: Vec<PathBuf> = done.get("agent_hooks").arr().iter().filter_map(|v| v.str().map(PathBuf::from)).collect();
    for (p, _) in hook_places() {
        if !places.contains(&p) {
            places.push(p);
        }
    }
    let recorded = |key: &str, at: &Path| done.get(key).arr().iter().any(|p| p.str().map(Path::new) == Some(at));
    // Left there, the hooks run nothing: their commands are quiet when Corral is gone. The
    // record of what Corral set goes with it, so the task list's variable is named here.
    let still_there = |at: &Path, why: &str, list: bool| {
        let (at, list) = (short(at), if list { trf!(", and {TASK_LIST} in its env", ", y {TASK_LIST} en su env") } else { String::new() });
        step(&trf!("{at}: Corral's hooks are still there ({why}); take out the hooks that run corral context --agent-start, corral _turn-review and corral _shell-check{list}",
                   "{at}: los hooks de Corral siguen ahí ({why}); quita los hooks que ejecutan corral context --agent-start, corral _turn-review y corral _shell-check{list}"), State::Warn)
    };
    for cfg_path in places {
        let ours = recorded("task_lists", &cfg_path);
        let read = match std::fs::read_to_string(&cfg_path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => Err(e.to_string()),
            Ok(text) => json::parse(&text).map(|cfg| (text, cfg)).map_err(|_| tr("it isn't plain JSON", "no es JSON simple").to_string()),
        };
        let (text, cfg) = match read {
            Ok(both) => both,
            Err(why) => {
                if recorded("agent_hooks", &cfg_path) {
                    still_there(&cfg_path, &why, ours);
                }
                continue;
            }
        };
        let hookless = without_corral_hooks(&cfg);
        let clean = if ours { without_task_list(&hookless) } else { hookless.clone() };
        if clean == cfg {
            continue;
        }
        let at = short(&cfg_path);
        let empty = matches!(&clean, Value::Obj(items) if items.is_empty());
        let removed = if empty && created.contains(&cfg_path.to_string_lossy().as_ref()) {
            std::fs::remove_file(&cfg_path).map_err(|e| e.to_string())
        } else if !backup(&cfg_path, saved) {
            Err(tr("couldn't keep a copy of it next to it", "no pude guardar una copia junto a él").into())
        } else {
            write_settings(&cfg_path, Some(&text), &(clean.to_json_pretty(2) + "\n"))
        };
        match removed {
            Ok(()) => step(&trf!("{at}: Corral's hooks", "{at}: los hooks de Corral"), State::Ok),
            Err(e) => still_there(&cfg_path, &e, clean != hookless),
        }
    }
}

/// With several agents installed and none chosen: the agent pane opens the first one
/// installed, and Settings changes it. With CORRAL_ASK=1, in a terminal, it asks once
/// instead (the answer comes from /dev/tty, since the install line reads its script from
/// a pipe), and Enter keeps the first one installed. The install record remembers
/// that it asked, so an update doesn't ask again; Settings changes it later.
fn ask_agent(before: &Value, done: &mut Value) {
    use std::io::{BufRead, Write};
    if before.get("agent_asked") == &Value::Bool(true) {
        done.set("agent_asked", true.into());
        return;
    }
    if env::config().get("agent").str().is_some() {
        return;
    }
    let found: Vec<(&str, &str)> = env::AGENTS.iter().filter(|(cmd, _)| env::which(cmd).is_some()).copied().collect();
    if found.len() < 2 {
        return;
    }
    // Without CORRAL_ASK, the first one installed; Settings changes it.
    if !asks() || !std::io::stdout().is_terminal() {
        step(&trf!("the agent pane opens the first agent installed, {} now (Settings changes it: agents)",
                   "el panel del agente abre el primer agente instalado, {} ahora (Ajustes lo cambia: agentes)", found[0].1), State::Ok);
        return;
    }
    let Ok(tty) = std::fs::OpenOptions::new().read(true).write(true).open("/dev/tty") else { return };
    let s = style();
    println!("\n  {}{}{}", s.bold, tr("Several agents are installed. Which one should the agent pane open?",
                                         "Hay varios agentes instalados. ¿Cuál abre el panel del agente?"), s.off);
    for (i, (_, name)) in found.iter().enumerate() {
        println!("    {}. {name}", i + 1);
    }
    print!("  {}", trf!("Number, or Enter for the first one installed ({}): ", "Número, o Enter para el primero instalado ({}): ", found[0].1));
    let _ = std::io::stdout().flush();
    let mut answer = String::new();
    let _ = std::io::BufReader::new(tty).read_line(&mut answer);
    done.set("agent_asked", true.into());
    match answer.trim().parse::<usize>().ok().and_then(|n| n.checked_sub(1)).and_then(|i| found.get(i)) {
        Some((cmd, name)) => {
            let mut cfg = env::config();
            cfg.set("agent", (*cmd).into());
            theme::write_config(&cfg);
            step(&trf!("the agent pane opens {name} (Settings changes it: agents)",
                       "el panel del agente abre {name} (Ajustes lo cambia: agentes)"), State::Ok);
        }
        None => step(&trf!("the agent pane opens the first agent installed, {} now (Settings changes it: agents)",
                           "el panel del agente abre el primer agente instalado, {} ahora (Ajustes lo cambia: agentes)", found[0].1), State::Ok),
    }
}

/// Who reviews your agents' work, asked once, on a first installation in a terminal,
/// with the questions before anything installs: the reviewers installed, in the words of
/// the settings window's review tab, each with its default model (the window's menu of
/// its models chooses another). Enter keeps auto (Claude Code if it is installed, else
/// agy), and so does any answer that isn't a number listed.
/// Not when you already chose one, nor on an update, nor without a terminal: Settings
/// (review) or `corral config review_agent` choose it then. True when it asked, for the
/// install record.
fn ask_reviewer(before: &Value) -> bool {
    use std::io::{BufRead, Write};
    if before.get("reviewer_asked") == &Value::Bool(true) {
        return true;
    }
    let options = reviewer_options(|p| which(p).is_some());
    if !reviewer_question_due(before, &env::config(), &options) || !can_ask() {
        return false;
    }
    let Ok(tty) = std::fs::OpenOptions::new().read(true).write(true).open("/dev/tty") else { return false };
    let s = style();
    println!("\n  {}{}{}", s.bold, tr("Who reviews your agents' work? A second agent, apart from the one that works:",
                                         "¿Quién revisa el trabajo de tus agentes? Un segundo agente, aparte del que trabaja:"), s.off);
    println!("  {}", tr("it can be another provider than your agent's, and it gets the code and Corral's record, never the conversation.",
                        "puede ser otro proveedor que el de tu agente, y recibe el código y el registro de Corral, nunca la conversación."));
    for (i, (_, _, text)) in options.iter().enumerate() {
        println!("    {}. {text}", i + 1);
    }
    print!("  {}", trf!("Number, or Enter for {}: ", "Número, o Enter para {}: ", options[0].2));
    let _ = std::io::stdout().flush();
    let mut answer = String::new();
    let _ = std::io::BufReader::new(tty).read_line(&mut answer);
    // Read again: what was chosen while the question waited stays.
    let mut cfg = env::config();
    if set_reviewer(&answer, &options, &mut cfg) {
        if let Err(e) = theme::try_write_config(&cfg) {
            step(&trf!("couldn't save who reviews ({e}); Settings chooses it (review)", "no pude guardar quién revisa ({e}); Ajustes lo elige (revisión)"), State::Warn);
            return false;
        }
    }
    true
}

/// Whether a reviewer is chosen (auto chosen counts).
fn reviewer_chosen(cfg: &Value) -> bool {
    cfg.get("review_agent").str().is_some_and(|v| !v.trim().is_empty())
}

/// Whether the question is for this installation: the first one, with settings it can
/// read (an answer must not replace ones it can't), no reviewer chosen and at least one installed.
fn reviewer_question_due(before: &Value, cfg: &Value, options: &[(&str, &str, &str)]) -> bool {
    before.get("version").is_null() && !env::config_unreadable(cfg) && !reviewer_chosen(cfg) && !options.is_empty()
}

/// The answer into the settings, as `corral config review_agent REVIEWER MODEL` saves it
/// (`default`: no review_model). False when it keeps auto, or a reviewer was chosen
/// meanwhile, or the settings can't be read: then they don't change.
fn set_reviewer(answer: &str, options: &[(&'static str, &'static str, &'static str)], cfg: &mut Value) -> bool {
    if env::config_unreadable(cfg) || reviewer_chosen(cfg) {
        return false;
    }
    let Some(&(reviewer, model, _)) = chosen_reviewer(answer, options) else { return false };
    cfg.set("review_agent", reviewer.into());
    if model == "default" {
        cfg.remove("review_model");
    } else {
        cfg.set("review_model", model.into());
    }
    true
}

/// The review tab's options whose reviewer is installed.
fn reviewer_options(installed: impl Fn(&str) -> bool) -> Vec<(&'static str, &'static str, &'static str)> {
    crate::settings::reviewers().into_iter().filter(|(tool, _, _)| installed(tool)).collect()
}

/// The option a number names; None for Enter, or anything else.
fn chosen_reviewer<'a>(answer: &str, options: &'a [(&'static str, &'static str, &'static str)]) -> Option<&'a (&'static str, &'static str, &'static str)> {
    answer.trim().parse::<usize>().ok().and_then(|n| n.checked_sub(1)).and_then(|i| options.get(i))
}

/// Who reviews, in the installation's steps: the reviewer and where a review sends the
/// code, or what is missing, and that Settings changes it.
fn reviewer_step() {
    let reviewer = crate::review::Reviewer::chosen();
    match reviewer.found() {
        Some(false) => step(&trf!("{} (Settings changes it: review)", "{} (Ajustes lo cambia: revisión)", reviewer.missing()), State::Warn),
        _ => step(&trf!("reviewer: {}; a review sends the code to {} (Settings changes it and its model: review)",
                        "revisor: {}; una revisión envía el código a {} (Ajustes lo cambia, y su modelo: revisión)",
                        reviewer.shown(), reviewer.sends_to()), State::Ok),
    }
}

/// The Python console's packages (IPython, cloudpickle, pyarrow, duckdb) into uv's cache,
/// so the first Python console starts at once instead of downloading them then.
fn python_ready() {
    let Some(uv) = which("uv") else { return };
    println!("  {}", tr("… preparing the Python console (uv downloads IPython, pyarrow and duckdb once)",
                        "… preparo la consola de Python (uv descarga IPython, pyarrow y duckdb una vez)"));
    // net: python-console: corral install fills uv's cache with the console's Python and packages
    let mut c = Command::new(uv);
    // As a console outside a project starts: in your home folder, with the same choice
    // of Python (a uv-managed one when uv would otherwise take the system's).
    c.current_dir(env::home()).args(["run", "--no-project"]).args(crate::versions::uv_python_args(&env::home()));
    for p in crate::console::PYTHON_PACKAGES {
        c.args(["--with", p]);
    }
    // It imports them all, then says which Python and which versions it got.
    let script = "import platform, importlib.metadata as m, IPython, cloudpickle, pyarrow, duckdb\nprint('Python', platform.python_version())\nfor p in ('ipython', 'cloudpickle', 'pyarrow', 'duckdb'): print(p, m.version(p))";
    let out = c.args(["python", "-c", script]).stdin(Stdio::null()).stderr(Stdio::null()).output().ok().filter(|o| o.status.success());
    if let Some(out) = out {
        let text = String::from_utf8_lossy(&out.stdout);
        let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
        let python = lines.next().unwrap_or("Python").to_string();
        let pkgs: Vec<String> = lines.map(String::from).collect();
        let pkgs = and_list(&pkgs.iter().map(String::as_str).collect::<Vec<_>>());
        step(&trf!("Python console ready: {python} with {pkgs}, in uv's cache", "consola de Python lista: {python} con {pkgs}, en la caché de uv"), State::Ok);
    } else {
        step(tr("couldn't prepare the Python console; its first start downloads what it needs", "no pude preparar la consola de Python; su primer arranque descarga lo que necesita"), State::Warn);
    }
}

/// The system's release name (noble, jammy, bookworm…), from /etc/os-release.
fn linux_codename() -> Option<String> {
    let text = std::fs::read_to_string("/etc/os-release").ok()?;
    let value = |key: &str| text.lines().find_map(|l| l.strip_prefix(key)).map(|v| v.trim_matches('"').to_string()).filter(|v| !v.is_empty());
    value("UBUNTU_CODENAME=").or_else(|| value("VERSION_CODENAME="))
}

/// The releases Posit's package manager still compiles R packages for, by codename (its
/// status, p3m.dev/__api__/status, lists them): Ubuntu 22.04, 24.04 and 26.04, and
/// Debian 13. It stopped with Ubuntu 20.04 and Debian 11 and 12, which keep the builds
/// made before that and get only the source of newer versions.
const P3M_RELEASES: [&str; 4] = ["jammy", "noble", "resolute", "trixie"];

/// Posit's build for any Linux with glibc 2.28 or newer (Debian 12, Fedora, Arch…). Its
/// packages carry the libraries they link to (cairo, freetype…) inside, so they need
/// nothing from the system; but a few (arrow, ragg, textshaping) come only as source, and
/// its fontconfig, older than a new system's, may print a warning with the first plot. So
/// a release's own build goes first where Posit has one.
const MANYLINUX: &str = "manylinux_2_28";

/// Where Posit's package manager has R packages compiled for this system: the release's
/// own build, else the one for any Linux with glibc 2.28 or newer. None on macOS and on a
/// Linux without glibc (Alpine).
fn p3m_platform() -> Option<String> {
    static PLATFORM: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    if !cfg!(target_os = "linux") {
        return None;
    }
    PLATFORM.get_or_init(|| p3m_platform_for(linux_codename().as_deref(), glibc())).clone()
}

fn p3m_platform_for(codename: Option<&str>, glibc: Option<(u32, u32)>) -> Option<String> {
    match codename {
        Some(c) if P3M_RELEASES.contains(&c) => Some(c.to_string()),
        _ => glibc.is_some_and(|v| v >= (2, 28)).then(|| MANYLINUX.to_string()),
    }
}

/// glibc's version, from `getconf GNU_LIBC_VERSION`; None without glibc.
fn glibc() -> Option<(u32, u32)> {
    let out = output(Command::new("getconf").arg("GNU_LIBC_VERSION")).ok()?;
    out.status.success().then(|| glibc_from(&String::from_utf8_lossy(&out.stdout)))?
}

/// "glibc 2.39" as (2, 39).
fn glibc_from(text: &str) -> Option<(u32, u32)> {
    let mut v = text.trim().strip_prefix("glibc ")?.split('.');
    let number = |s: Option<&str>| s?.chars().take_while(char::is_ascii_digit).collect::<String>().parse().ok();
    Some((number(v.next())?, number(v.next())?))
}

/// R packages into your own R library: no sudo. From where r_repos_code says: by
/// default Posit's snapshot of three days ago, already compiled for this system where
/// Posit builds for it (p3m_platform; otherwise from source, which needs a compiler).
/// With pak in your R it installs them with pak, as you would; what then doesn't load
/// goes in again from Posit's build for any Linux (r_install_portable), and only then
/// does install.packages try: after pak, it would take the same build that didn't load
/// (11 s more on a fresh Ubuntu, for nothing). Without pak, install.packages first,
/// then that build. True when R can load them all afterwards.
fn r_install(r: &Path, pkgs: &[&str]) -> bool {
    ensure_pak(r);
    if has_pak() {
        run_r(r, &r_install_code(pkgs, true)) || r_install_portable(r, pkgs) || run_r(r, &r_install_code(pkgs, false))
    } else {
        run_r(r, &r_install_code(pkgs, false)) || r_install_portable(r, pkgs)
    }
}

/// A package from a release's own build links to the system's libraries, and a new
/// system can lack one: on a fresh Ubuntu 26.04, unigd (httpgd's) doesn't load without
/// libtiffxx.so.6. Those that don't load, with whatever they need that doesn't either,
/// go in again from Posit's build for any Linux, which carries its libraries inside: no
/// sudo, and before the installer asks for it. Only with Posit's repositories, not with
/// yours (CORRAL_R_REPOS, an institution's mirror). A new R process says whether they
/// load: the one that found them broken keeps the old lazy-load database of each, and
/// would call the new one corrupt.
fn r_install_portable(r: &Path, pkgs: &[&str]) -> bool {
    p3m_platform().is_some_and(|p| p != MANYLINUX) && run_r(r, &r_portable_code(pkgs))
        && setup::r_packages(r, pkgs).iter().all(|h| *h)
}

fn r_portable_code(pkgs: &[&str]) -> String {
    let list = pkgs.iter().map(|p| format!("\"{p}\"")).collect::<Vec<_>>().join(", ");
    let repos = r_repos_code(Some(MANYLINUX));
    format!(r#"{R_LIB}
{repos}
if (!posit) quit(status = 1)
pkgs <- c({list})
db <- tryCatch(available.packages(), error = function(e) NULL)
need <- if (is.null(db)) pkgs else unique(c(pkgs, unlist(tools::package_dependencies(pkgs, db = db, which = c("Depends", "Imports"), recursive = TRUE))))
need <- setdiff(need, rownames(installed.packages(priority = "base")))
broken <- need[!vapply(need, loads, logical(1))]
if (!length(broken)) quit(status = 1)
try(install.packages(broken, lib = lib, quiet = TRUE), silent = TRUE) # net: r-packages"#)
}

/// pak installs R's packages: from Posit's package manager, and on Linux with the system
/// libraries they need when the installer may run sudo. An R without it gets it first,
/// once, from pak's own repository, built for this system, as pak's install page says;
/// if that fails, install.packages does the job.
fn ensure_pak(r: &Path) {
    static TRIED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if has_pak() || TRIED.swap(true, std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    println!("  {}", tr("… installing pak in your R library, which installs R's packages", "… instalo pak en tu biblioteca de R, que instala los paquetes de R"));
    if run_r(r, &pak_install_code()) {
        set_has_pak(true);
        step(&trf!("{} in your R library", "{} en tu biblioteca de R", with_versions(r, &["pak"])), State::Ok);
    } else {
        step(&trf!("couldn't install pak; R's packages go in with install.packages. What R said: {}",
                   "no pude instalar pak; los paquetes de R entran con install.packages. Lo que dijo R: {}", short(&r_log())), State::Warn);
    }
}

fn pak_install_code() -> String {
    format!(r#"{R_LIB}
pak_repo <- sprintf("https://r-lib.github.io/p/pak/stable/%s/%s/%s", .Platform$pkgType, R.Version()$os, R.Version()$arch)
try(install.packages("pak", lib = lib, repos = pak_repo, quiet = TRUE), silent = TRUE) # net: r-packages
quit(status = if (loads("pak")) 0 else 1)"#)
}

/// Where R's output goes while the installer puts packages in: kept, so a package that
/// didn't go in can be looked into. Started over once it passes 1 MB.
fn r_log() -> PathBuf {
    state().join("corral/install-r.log")
}

/// The install log, opened to add to it, readable only by you: what R and rig print while
/// they install can name your repositories, and an institution's may carry a password.
/// None when it can't be made private (one another user owns, say): then nothing is kept.
fn open_private_log(log: &Path) -> Option<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    // One made before this version may be readable by others, and a reader that opened it
    // then would still see what is added: it is replaced by a new file instead.
    if std::fs::symlink_metadata(log).is_ok_and(|m| m.permissions().mode() & 0o077 != 0 || !m.is_file()) {
        std::fs::remove_file(log).ok()?;
    }
    let f = std::fs::OpenOptions::new().create(true).append(true).mode(0o600).open(log).ok()?;
    f.set_permissions(std::fs::Permissions::from_mode(0o600)).ok()?;
    Some(f)
}

/// R code run without your .Rprofile, its output added to r_log; true when it ends with
/// status 0.
fn run_r(r: &Path, code: &str) -> bool {
    run_r_from(r, code).0
}

/// run_r, and where in r_log this run's output starts: the length of the file it opened,
/// which is a new one when it replaced the log; None when it couldn't open it, so R's
/// output went nowhere.
fn run_r_from(r: &Path, code: &str) -> (bool, Option<u64>) {
    use std::io::Write;
    let log = r_log();
    let _ = std::fs::create_dir_all(log.parent().unwrap_or(Path::new(".")));
    if std::fs::metadata(&log).is_ok_and(|m| m.len() > 1 << 20) {
        let _ = std::fs::remove_file(&log);
    }
    let out = open_private_log(&log);
    let start = out.as_ref().and_then(|f| f.metadata().ok()).map(|m| m.len());
    let (stdout, stderr) = match out.as_ref().map(|f| (f.try_clone(), f.try_clone())) {
        Some((Ok(a), Ok(b))) => {
            let mut f = &a;
            // net: text: it only looks for the install line, to head the log with it
            let _ = writeln!(f, "\n==> {} {}", env::stamp(), code.lines().rev().find(|l| l.contains("install.packages") || l.contains("pak::pak")).unwrap_or("").trim());
            (Stdio::from(a), Stdio::from(b))
        }
        _ => return (run_r_quiet(r, code), None),
    };
    let ok = Command::new(r).args(["--no-init-file", "-e", code]).stdin(Stdio::null()).stdout(stdout)
        .stderr(stderr).status().is_ok_and(|s| s.success());
    (ok, start)
}

/// R code run as run_r does, with its output going nowhere: the log couldn't be opened.
fn run_r_quiet(r: &Path, code: &str) -> bool {
    Command::new(r).args(["--no-init-file", "-e", code]).stdin(Stdio::null()).stdout(Stdio::null())
        .stderr(Stdio::null()).status().is_ok_and(|s| s.success())
}

/// Whether R packages come already compiled here: on Linux, with glibc 2.28 or newer
/// (p3m_platform) and Posit's snapshot, not repositories you named in CORRAL_R_REPOS nor
/// ones R keeps of its own (an institution's mirror in R's Rprofile.site, r_probe), which
/// Corral can't tell have them compiled for Linux; on macOS, with an R from CRAN or rig
/// (in /Library/Frameworks), which takes CRAN's compiled packages for macOS
/// (r_install_binary_code). Homebrew's R compiles every package.
fn r_binaries() -> bool {
    if cfg!(target_os = "macos") {
        crate::versions::rscript().or_else(|| which("Rscript")).and_then(|r| std::fs::canonicalize(r).ok())
            .is_some_and(|r| r.starts_with("/Library/Frameworks/R.framework"))
    } else {
        linux_binaries(p3m_platform().is_some(), std::env::var("CORRAL_R_REPOS").ok().as_deref(),
                       R_KEEPS_OWN_REPOS.load(std::sync::atomic::Ordering::Relaxed))
    }
}

fn linux_binaries(platform: bool, your_repos: Option<&str>, r_own_repos: bool) -> bool {
    platform && !r_own_repos && your_repos.is_none_or(|v| v.trim().is_empty())
}

/// The R code r_install runs: into the first library of R_LIBS_USER (yours), from
/// Posit's compiled packages where there are some, then CRAN. pak installs the system
/// libraries they need (on Linux, with sudo) only when the installer may run sudo
/// (sudo_ok); otherwise system_libs_hint says which, when something doesn't load.
fn r_install_code(pkgs: &[&str], pak: bool) -> String {
    r_install_code_with(pkgs, pak, cfg!(target_os = "linux") && sudo_ok())
}

fn r_install_code_with(pkgs: &[&str], pak: bool, sysreqs: bool) -> String {
    let list = pkgs.iter().map(|p| format!("\"{p}\"")).collect::<Vec<_>>().join(", ");
    let sysreqs = if sysreqs { "TRUE" } else { "FALSE" };
    let pak_line = format!("options(pkg.sysreqs = {sysreqs})\n  pak::pak(pkgs, lib = lib, upgrade = FALSE, ask = FALSE)"); // net: r-packages
    let install = if pak {
        pak_line.as_str()
    } else {
        "install.packages(pkgs, lib = lib, quiet = TRUE)" // net: r-packages
    };
    let repos = r_repos_code(p3m_platform().as_deref());
    format!(r#"{R_LIB}
{repos}
pkgs <- c({list})
try({{
  {install}
}}, silent = TRUE)
quit(status = if (all(vapply(pkgs, loads, logical(1)))) 0 else 1)"#)
}

/// r_install_code with install.packages, but only packages already compiled for this
/// system (macOS's binaries): none of them is compiled from source.
fn r_install_binary_code(pkgs: &[&str]) -> String {
    // net: r-packages
    r_install_code(pkgs, false).replace("install.packages(pkgs, lib = lib, quiet = TRUE)", r#"install.packages(pkgs, lib = lib, quiet = TRUE, type = "binary")"#)
}

/// The start of the R code that installs packages: into the first library of R_LIBS_USER
/// (yours), with R's User-Agent, by which Posit's server picks compiled packages, and
/// loads(), which says in the log why a package that went in doesn't load.
const R_LIB: &str = r#"lib <- strsplit(Sys.getenv("R_LIBS_USER"), .Platform$path.sep)[[1]][1]
if (is.na(lib) || !nzchar(lib)) lib <- .libPaths()[1]
lib <- path.expand(lib)
dir.create(lib, recursive = TRUE, showWarnings = FALSE)
options(HTTPUserAgent = sprintf("R/%s R (%s)", getRversion(), paste(getRversion(), R.version$platform, R.version$arch, R.version$os)))
loads <- function(p) tryCatch({ loadNamespace(p, lib.loc = c(lib, .libPaths())); TRUE },
  error = function(e) { message(p, " doesn't load: ", conditionMessage(e)); FALSE })"#;

/// httpgd and unigd on macOS. Posit's snapshot has httpgd only as source there, which
/// needs Xcode's command line tools to compile, and its own build of unigd links to
/// XQuartz (/opt/X11), which a Mac doesn't have: it goes in and doesn't load. CRAN's
/// builds of both carry cairo inside. So the two come from CRAN's compiled packages, only
/// in the versions the snapshot (or your repository) has, so nothing newer than the
/// snapshot gets in; what they need comes from the snapshot first, as usual. When the
/// versions differ, it prints a line per package that differs, after CRAN_DIFFERS:
/// where the versions came from (snapshot or yours), whether CRAN's is newer (ahead) or
/// older (behind), the package, its version there and CRAN's.
fn httpgd_from_cran_code() -> String {
    let repos = r_repos_code(None);
    format!(r#"{R_LIB}
{repos}
want <- c("unigd", "httpgd")
snap <- tryCatch(available.packages(repos = repos, type = "source"), error = function(e) NULL)
cran <- c(CRAN = "{CRAN}")
bin <- tryCatch(available.packages(repos = cran, type = "binary"), error = function(e) NULL)
same <- !is.null(snap) && !is.null(bin) && all(want %in% rownames(snap)) && all(want %in% rownames(bin)) &&
  identical(unname(snap[want, "Version"]), unname(bin[want, "Version"]))
if (same) {{
  deps <- unique(unlist(tools::package_dependencies(want, db = snap, which = c("Depends", "Imports"), recursive = TRUE)))
  deps <- setdiff(deps, c(want, rownames(installed.packages(lib.loc = c(lib, .libPaths())))))
  if (length(deps)) try(install.packages(deps, lib = lib, quiet = TRUE), silent = TRUE) # net: r-packages
  try(install.packages(want, lib = lib, repos = cran, type = "binary", dependencies = FALSE, quiet = TRUE), silent = TRUE) # net: r-packages
}} else {{
  message("CRAN's compiled unigd and httpgd aren't the snapshot's versions")
  if (!is.null(snap) && !is.null(bin)) for (p in want) {{
    v <- function(db) if (p %in% rownames(db)) unname(db[p, "Version"]) else "-"
    if (v(snap) != v(bin)) cat("{CRAN_DIFFERS}", if (posit) "snapshot" else "yours",
      if (v(snap) == "-" || (v(bin) != "-" && package_version(v(bin)) > package_version(v(snap)))) "ahead" else "behind",
      p, v(snap), v(bin), "\n")
  }}
}}
quit(status = if (loads("httpgd")) 0 else 1)"#)
}

/// What httpgd_from_cran_code prints before each package whose version CRAN's compiled
/// build for the Mac doesn't share with the snapshot (or your repository).
const CRAN_DIFFERS: &str = "corral-cran-differs:";

/// run_r, and what R printed after `mark` at the start of a line, in this run only: the
/// log keeps earlier runs, and each starts with a "==> " line.
fn run_r_marked(r: &Path, code: &str, mark: &str) -> (bool, Vec<String>) {
    let (ok, start) = run_r_from(r, code);
    let text = std::fs::read(r_log()).unwrap_or_default();
    (ok, marked(&this_run(&text, start), mark))
}

/// What this run wrote to the log, from `start` (run_r_from's): nothing when it couldn't
/// write there (a log you can read but not write keeps earlier runs' lines, which aren't
/// this run's).
fn this_run(log: &[u8], start: Option<u64>) -> String {
    match start {
        Some(s) if log.len() as u64 >= s => String::from_utf8_lossy(&log[s as usize..]).into_owned(),
        _ => String::new(),
    }
}

/// The lines of the log's last run that start with `mark`, without it.
fn marked(log: &str, mark: &str) -> Vec<String> {
    let this = &log[log.rfind("\n==> ").unwrap_or(0)..];
    this.lines().filter_map(|l| l.strip_prefix(mark)).map(|l| l.trim().to_string()).collect()
}

/// The step when httpgd didn't go in because CRAN's compiled unigd or httpgd for the Mac
/// isn't the version the snapshot (or your repository) has: which versions, when that
/// passes, and, when CRAN's is newer than the snapshot's, the command that takes it now.
/// None for lines it can't read.
fn cran_differs_step(lines: &[String]) -> Option<String> {
    let rows: Vec<Vec<&str>> = lines.iter().map(|l| l.split_whitespace().collect::<Vec<_>>()).collect();
    if rows.is_empty() || rows.iter().any(|r| r.len() != 5) {
        return None;
    }
    let (yours, ahead) = (rows.iter().any(|r| r[0] == "yours"), rows.iter().all(|r| r[1] == "ahead"));
    let side = |i: usize| -> String {
        let names: Vec<String> = rows.iter().map(|r| format!("{} {}", r[2], if r[i] == "-" { tr("none", "ninguna") } else { r[i] })).collect();
        and_list(&names.iter().map(String::as_str).collect::<Vec<_>>())
    };
    let (theirs, cran) = (side(3), side(4));
    let works = tr("Corral works, but R's plots won't reach Mirador or the agent until then",
                   "Corral funciona, pero los gráficos de R no llegan a Mirador ni al agente hasta entonces");
    Some(if yours {
        trf!("httpgd not yet: CRAN's compiled build for the Mac ({cran}) isn't the version your R repositories have ({theirs}), and Corral takes only that one. {works}: corral install brings it once they match.",
             "httpgd todavía no: la versión compilada de CRAN para Mac ({cran}) no es la que tienen tus repositorios de R ({theirs}), y Corral toma solo esa. {works}: corral install lo trae cuando coincidan.")
    } else if ahead {
        let now = format!("Rscript -e 'install.packages(c(\"unigd\", \"httpgd\"), repos = \"{CRAN}\", type = \"binary\")'"); // net: text
        trf!("httpgd not yet: CRAN's compiled build for the Mac is newer than the snapshot's ({cran}, against {theirs}), and Corral takes a version once it has been out three days. {works}: corral install, in a few days, brings it. To have it now, without that wait: {now}",
             "httpgd todavía no: la versión compilada de CRAN para Mac es más nueva que la del snapshot ({cran}, frente a {theirs}), y Corral toma una versión cuando lleva tres días publicada. {works}: corral install, en unos días, lo trae. Para tenerlo ya, sin esa espera: {now}")
    } else {
        trf!("httpgd not yet: CRAN hasn't compiled the snapshot's version for the Mac yet ({theirs}; CRAN has {cran}). {works}: corral install, in a few days, brings it.",
             "httpgd todavía no: CRAN aún no compila para Mac la versión del snapshot ({theirs}; CRAN tiene {cran}). {works}: corral install, en unos días, lo trae.")
    })
}

/// The R code that picks where R packages come from, in this order:
/// 1. CORRAL_R_REPOS, if you set it: repository URLs, separated by spaces or commas.
/// 2. The repository R already has, when it isn't a public one: an institution's
///    mirror, set by its administrators in R's Rprofile.site (R runs here without your
///    own .Rprofile). In a network that blocks CRAN and Posit, it's the one that works.
///    CRAN's and Posit's hosts are public: r-project.org's (cloud, cran, and on macOS the
///    cran-archive rig adds), p3m.dev, and packagemanager.posit.co (its older
///    packagemanager.rstudio.com), which rig sets in the Rprofile.site of each R it
///    installs, the installer's included. By host, not anywhere in the URL: a mirror
///    whose path names one of them is still yours. The host comes out with plain string
///    functions, not a character-class regex: R on macOS read the one this had first
///    differently, and kept rig's repositories there.
/// 3. Otherwise Posit's package manager as it was three days ago: no package newer than
///    72 hours, the same versions for everyone installing that day, compiled for your
///    system from `platform`'s build (p3m_platform) where there is one, and source
///    packages otherwise.
///    Live CRAN isn't added: install.packages takes the newest version it finds, and
///    that would undo the snapshot.
fn r_repos_code(platform: Option<&str>) -> String {
    let binaries = platform.map(|c| format!("P3M = paste0(\"https://p3m.dev/cran/__linux__/{c}/\", day), ")).unwrap_or_default();
    format!(r#"{R_OWN_REPOS}
set <- trimws(Sys.getenv("CORRAL_R_REPOS"))
day <- format(Sys.Date() - 3)
posit <- FALSE
repos <- if (nzchar(set)) {{
  urls <- strsplit(set, "[[:space:],]+")[[1]]
  stats::setNames(urls, paste0("CORRAL", seq_along(urls)))
}} else if (keep_own) {{
  own
}} else {{
  posit <- TRUE
  c({binaries}CRAN = paste0("https://p3m.dev/cran/", day))
}}
options(repos = repos)
message("repositories: ", paste(names(repos), sub("://[^/@]*@", "://***@", unname(repos), perl = TRUE), sep = " = ", collapse = ", "))"#)
}

/// The repositories R already has and which of them are public, as r_repos_code's 2 says;
/// keep_own is TRUE when some aren't: then r_repos_code keeps them all.
const R_OWN_REPOS: &str = r#"own <- getOption("repos")
own <- own[!is.na(own) & nzchar(own) & own != "@CRAN@"]
host <- sub("^[^:/]*://", "", tolower(own), perl = TRUE)
host <- sub(":[0-9]*$", "", sub("^.*@", "", sub("[/?#].*$", "", host, perl = TRUE), perl = TRUE), perl = TRUE)
public <- host %in% c("cran.rstudio.com", "p3m.dev", "packagemanager.posit.co", "packagemanager.rstudio.com") |
  host == "r-project.org" | endsWith(host, ".r-project.org")
keep_own <- length(own) && !all(public)"#;

/// Whether R keeps repositories of its own (R_OWN_REPOS's keep_own), which the installer's
/// R code then installs from: an institution's mirror, say, which may have duckdb only as
/// source (r_binaries). The probes that look for R's packages set it (r_probe); false
/// until one has run, as without R.
static R_KEEPS_OWN_REPOS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The version of each of `pkgs` in your R, as setup::r_package_versions, and in the same
/// R call, before any package loads, whether R keeps repositories of its own: read as the
/// installer's R code reads them (run_r: without your .Rprofile, with R's Rprofile.site),
/// for no other call to R.
fn r_probe(r: &Path, pkgs: &[&str]) -> Vec<Option<String>> {
    let (vers, rest) = setup::r_package_versions_and(r, pkgs, R_OWN_REPOS, r#"cat(if (keep_own) "repos: own\n" else "repos: public\n")"#);
    R_KEEPS_OWN_REPOS.store(rest.iter().any(|l| l == "repos: own"), std::sync::atomic::Ordering::Relaxed);
    vers
}

/// With pak in your R: the commands that install the system libraries these packages
/// need (pak::pkg_sysreqs), each with sudo, for you to run; Corral never runs sudo
/// itself. None without pak, or when pak has nothing to say.
fn system_libs_hint(r: &Path, pkgs: &[&str]) -> Option<String> {
    if !has_pak() {
        return known_system_libs(pkgs);
    }
    let list = pkgs.iter().map(|p| format!("\"{p}\"")).collect::<Vec<_>>().join(", ");
    let code = format!("sr <- tryCatch(pak::pkg_sysreqs(c({list})), error = function(e) NULL)
if (!is.null(sr)) cat(c(sr$pre_install, sr$install_scripts, sr$post_install), sep = \"\\n\")");
    let out = Command::new(r).args(["--no-init-file", "-e", &code]).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    with_sudo(&String::from_utf8_lossy(&out.stdout))
}

/// Without pak, the system libraries Corral knows the packages it installs need, as one
/// command to run with sudo: httpgd's (through unigd: cairo, freetype, fontconfig, png,
/// tiff, as pak lists them for Ubuntu 24.04), by the two -dev packages that bring them
/// all (cairo's brings freetype's, fontconfig's and png's) with names every Ubuntu and
/// Debian release has; Fedora's equivalents. A new Ubuntu, WSL's included, lacks some (CI
/// found libtiffxx.so.6 missing). None on macOS, where CRAN's builds carry them, and for
/// other packages.
fn known_system_libs(pkgs: &[&str]) -> Option<String> {
    if cfg!(target_os = "macos") || !pkgs.iter().any(|p| matches!(*p, "httpgd" | "unigd")) {
        return None;
    }
    if which("apt-get").is_some() {
        Some("sudo apt install libcairo2-dev libtiff-dev".into())
    } else if which("dnf").is_some() {
        Some("sudo dnf install cairo-devel libtiff-devel".into())
    } else {
        None
    }
}

/// pak's system commands (apt-get, dnf…), one per line, as one line to run with sudo.
/// Anything else pak printed is left out.
fn with_sudo(text: &str) -> Option<String> {
    const TOOLS: [&str; 8] = ["apt-get", "apt", "dnf", "yum", "zypper", "apk", "pacman", "sudo"];
    let lines: Vec<String> = text.lines().map(str::trim)
        .filter(|l| l.split_whitespace().next().is_some_and(|w| TOOLS.contains(&w)))
        .map(|l| if l.starts_with("sudo ") { l.to_string() } else { format!("sudo {l}") }).collect();
    (!lines.is_empty()).then(|| lines.join(" && "))
}

/// After a package didn't go in for lack of system libraries, on Linux with a terminal
/// and pak, when sudo isn't allowed yet: one question (Enter says yes) and your password,
/// so pak installs them. The command pak would run, when you said yes.
fn system_libs_offer(r: &Path, pkgs: &[&str]) -> Option<String> {
    if !cfg!(target_os = "linux") || sudo_ok() || !can_ask() || !has_pak() {
        return None;
    }
    let cmd = system_libs_hint(r, pkgs)?;
    println!("  {}", trf!("{} needs system libraries: {cmd}", "{} necesita librerías del sistema: {cmd}", and_list(pkgs)));
    (ask(&format!("  {}", tr("Install them with pak?", "¿Las instalo con pak?"))) == Some(true) && sudo_now()).then_some(cmd)
}

/// After R packages didn't install or load: what pak says they need from the system.
fn system_libs_step(r: &Path, pkgs: &[&str]) {
    if let Some(cmd) = system_libs_hint(r, pkgs) {
        println!("    {}", trf!("If a system library is missing, this installs what they need: {cmd}",
                                "Si falta una librería del sistema, esto instala lo que necesitan: {cmd}"));
    }
    println!("    {}", trf!("What R said: {}", "Lo que dijo R: {}", short(&r_log())));
}

/// httpgd, which draws R's plots for Mirador and the agent. If it can't be installed
/// (it needs cairo and libpng from the system), Corral works without plots there, and
/// the step says how to add it later, with pak's list of what the system lacks.
/// Some("httpgd") when it tried and couldn't, for the install's ping.
/// The command that installs what httpgd needs from the system, when it didn't load for
/// lack of it, for the closing lines: the installation finishes without waiting.
static HTTPGD_LIBS: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// What kept R from being ready, when you said yes to installing it, for the closing lines.
static R_NOT_READY: std::sync::OnceLock<String> = std::sync::OnceLock::new();

fn r_httpgd() -> Option<&'static str> {
    let r = crate::versions::rscript().or_else(|| which("Rscript"))?;
    if setup::r_packages(&r, &["httpgd"])[0] {
        return None;
    }
    println!("  {}", tr("… installing httpgd in your R library, for R's plots (seconds; a few minutes if it has to compile)",
                        "… instalo httpgd en tu biblioteca de R, para los gráficos de R (segundos; unos minutos si hay que compilarlo)"));
    // On macOS, compiled from CRAN when R takes compiled packages; otherwise, or if that
    // didn't work, as any other package (compiled from source where there is no binary).
    let (from_cran, differs) = if cfg!(target_os = "macos") && r_binaries() {
        run_r_marked(&r, &httpgd_from_cran_code(), CRAN_DIFFERS)
    } else {
        (false, Vec::new())
    };
    if from_cran || r_install(&r, &["httpgd"]) {
        let names = with_versions(&r, &["httpgd"]);
        step(&trf!("{names} in your R library (R's plots in Mirador)", "{names} en tu biblioteca de R (los gráficos de R en Mirador)"), State::Ok);
        None
    } else if let Some(text) = cran_differs_step(&differs) {
        // Not from CRAN's build, and the snapshot's didn't build or load either: why, and when.
        step(&text, State::Warn);
        Some("httpgd")
    } else if let Some(cmd) = system_libs_offer(&r, &["httpgd"]) {
        // You said yes and gave your password: pak installs the libraries, and httpgd again.
        println!("  {}", trf!("… pak installs what httpgd needs from the system ({cmd}) and httpgd", "… pak instala lo que httpgd necesita del sistema ({cmd}) y httpgd"));
        if r_install(&r, &["httpgd"]) {
            let names = with_versions(&r, &["httpgd"]);
            step(&trf!("{names} in your R library (R's plots in Mirador)", "{names} en tu biblioteca de R (los gráficos de R en Mirador)"), State::Ok);
            return None;
        }
        step(&trf!("couldn't install httpgd: Corral works, but R's plots won't reach Mirador or the agent. What R said: {}",
                   "no pude instalar httpgd: Corral funciona, pero los gráficos de R no llegan a Mirador ni al agente. Lo que dijo R: {}", short(&r_log())), State::Warn);
        Some("httpgd")
    } else {
        step(&trf!("couldn't install httpgd: Corral works, but R's plots won't reach Mirador or the agent until you install it: {}",
                   "no pude instalar httpgd: Corral funciona, pero los gráficos de R no llegan a Mirador ni al agente hasta que lo instales: {}",
                   install_r(&["httpgd"])), State::Warn);
        system_libs_step(&r, &["httpgd"]);
        if let Some(cmd) = system_libs_hint(&r, &["httpgd"]) {
            let _ = HTTPGD_LIBS.set(cmd);
        }
        Some("httpgd")
    }
}

/// nanoparquet, which View() writes R's tables with (faster than arrow, and R's memory
/// stays steady in a long session). If it fails, View() keeps working with arrow or CSV.
/// Some("nanoparquet") when it tried and couldn't, for the install's ping.
fn r_nanoparquet() -> Option<&'static str> {
    let r = crate::versions::rscript().or_else(|| which("Rscript"))?;
    if setup::r_packages(&r, &["nanoparquet"])[0] {
        return None;
    }
    println!("  {}", tr("… installing nanoparquet in your R library (seconds; a minute or two if it has to compile)",
                        "… instalo nanoparquet en tu biblioteca de R (segundos; uno o dos minutos si hay que compilarlo)"));
    let ok = r_install(&r, &["nanoparquet"]);
    if ok {
        let names = with_versions(&r, &["nanoparquet"]);
        step(&trf!("{names} in your R library", "{names} en tu biblioteca de R"), State::Ok);
        None
    } else {
        step(&trf!("couldn't install nanoparquet; View() uses arrow or CSV meanwhile. To try again: {}",
                   "no pude instalar nanoparquet; mientras tanto View() usa arrow o CSV. Para reintentarlo: {}", install_r(&["nanoparquet"])), State::Warn);
        system_libs_step(&r, &["nanoparquet"]);
        Some("nanoparquet")
    }
}

/// duckdb and DBI, which SQL in R runs on (corral_sql), only where they come already
/// compiled (r_binaries): elsewhere compiling duckdb takes a long while, and the checklist
/// says how. Its probe reads again whether R keeps repositories of its own, in the same R
/// call: R may have come with this run, from rig. Some("duckdb") when it tried and
/// couldn't, for the install's ping.
fn r_duckdb() -> Option<&'static str> {
    let r = crate::versions::rscript().or_else(|| which("Rscript"))?;
    if r_probe(&r, &["duckdb", "DBI"]).iter().all(Option::is_some) || !r_binaries() {
        return None;
    }
    println!("  {}", tr("… installing duckdb and DBI in your R library, already compiled (SQL in R)",
                        "… instalo duckdb y DBI en tu biblioteca de R, ya compilados (SQL en R)"));
    // On macOS only a compiled one: R would otherwise compile it from source wherever the
    // repository has no build for this Mac, and that takes a long while.
    let ok = if cfg!(target_os = "macos") { run_r(&r, &r_install_binary_code(&["duckdb", "DBI"])) } else { r_install(&r, &["duckdb", "DBI"]) };
    if ok {
        let names = with_versions(&r, &["duckdb", "DBI"]);
        step(&trf!("{names} in your R library (SQL in R)", "{names} en tu biblioteca de R (SQL en R)"), State::Ok);
        None
    } else {
        step(&trf!("couldn't install duckdb; SQL in R needs it. To try again: {}",
                   "no pude instalar duckdb; SQL en R lo necesita. Para reintentarlo: {}", install_r(&["duckdb", "DBI"])), State::Warn);
        system_libs_step(&r, &["duckdb", "DBI"]);
        Some("duckdb")
    }
}

fn install(src: &Path, in_place: bool, again: &str) -> Result<(), String> {
    let s = style();
    println!("{}Corral {VERSION}{}: {}", s.bold, s.off,
             tr("checking what it needs, without changing anything yet.", "reviso lo que necesita, sin cambiar nada todavía."));
    // It brings what it can unless it has to ask first (CORRAL_ASK=1) and can't.
    let offer = !asks() || can_ask();
    // Without a terminal, sudo is used where it needs no password (CI, a container); with
    // one, only after a question you answered yes (sudo_now).
    SUDO_OK.store(unattended_sudo(), std::sync::atomic::Ordering::Relaxed);
    let mut rows = checks(in_place, src);
    if !report(&rows, again, offer) {
        // When all that's missing is what the installer can bring, it brings it (asking
        // first with CORRAL_ASK=1) and checks again; if you say no or something fails, the steps to
        // do it yourself. Anything else missing, report already gave its steps.
        let only_brought = offer && rows.iter().filter(|r| r.state == State::Missing).all(|r| r.brings.is_some());
        let mut brought = None;
        let ok = only_brought && {
            brought = bring(&rows);
            rows = checks(in_place, src);
            brought == Some(true) && rows.iter().all(|r| r.state != State::Missing)
        };
        if !ok {
            if only_brought {
                missing_steps(&rows, again, false, brought.is_none());
            }
            let missing: Vec<&str> = rows.iter().filter(|r| r.state == State::Missing)
                .map(|r| if r.id.is_empty() { "other" } else { r.id }).collect();
            count_stop(&missing, in_place);
            std::process::exit(1);
        }
        step(tr("everything needed is here now", "ya está todo lo necesario"), State::Ok);
    }
    // The questions, together, before anything is installed: after them it runs on its own.
    let want_r = r_question();
    let reviewer_asked = ask_reviewer(&env::read_json(&manifest()));
    update_yours();
    println!("\n{}{}{}", s.bold, tr("Installing", "Instalando"), s.off);
    migrate_old_install();
    let before = env::read_json(&manifest());
    // A record that is there but can't be read can't say the installation started
    // balanced: it keeps ask, like one from before (from_before_balanced).
    let mut before_for_approvals = before.clone();
    if from_before_balanced() && before.get("version").is_null() {
        before_for_approvals.set("version", "unknown".into());
    }
    let settled = keep_approvals(&before_for_approvals);
    let mut done = Value::obj();
    done.set("version", VERSION.into());
    if let Some(v) = updated_from(&before, VERSION) {
        done.set("updated_from", v.into());
    }
    // Installs from here on start balanced: keeps_ask leaves their updates alone. One from
    // before whose ask couldn't be saved (unreadable settings) keeps its old record.
    if settled {
        done.set("agents_default", "balanced".into());
    }
    let (y, mo, d, h, mi, _) = env::local_now();
    done.set("date", format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}").into());
    done.set("in_place", in_place.into());
    for key in ["fresh_keys_user", "fresh_keys_corral"] {
        done.set(key, Value::Arr(before.get(key).arr().to_vec()));
    }
    for key in ["fresh_created", "rprofile_created", "herdr_created"] {
        if before.get(key) == &Value::Bool(true) {
            done.set(key, true.into());
        }
    }
    let mut saved: Vec<String> = before.get("backups").arr().iter().filter_map(|v| v.str().map(String::from)).collect();
    let earlier = saved.len();
    // The folders its files and links go in that aren't there yet: the ones the steps
    // below make are Corral's, which uninstalling takes once empty (made_folders).
    done.set("made_folders", Value::Arr(before.get("made_folders").arr().to_vec()));
    let missing: Vec<PathBuf> = file_folders().into_iter().filter(|d| !d.exists()).collect();

    let dest = if in_place { src.to_path_buf() } else { place(src)? };
    done.set("folder", dest.to_string_lossy().to_string().into());
    let exe = dest.join("rs/target/release/corral");
    if !exe.is_file() {
        return Err(trf!("{} is missing: build it with cargo build --release in {}", "falta {}: compílalo con cargo build --release en {}",
                        exe.display(), dest.join("rs").display()));
    }
    link(&exe, &bin().join("corral"))?;
    step(&trf!("corral {VERSION} command in {}", "comando corral {VERSION} en {}", short(&bin().join("corral"))), State::Ok);
    // R first, while sudo still has your password; then the package Corral needs in it.
    // If either fails, the closing lines say so (R_NOT_READY).
    if want_r {
        let r = r_with_rig();
        if !r {
            let _ = R_NOT_READY.set(tr("R wasn't installed", "R no se instaló").into());
        } else if !bring_r_packages() {
            let _ = R_NOT_READY.set(tr("jsonlite didn't go in, and Corral needs it in R", "jsonlite no entró, y Corral lo necesita en R").into());
        }
    }
    for (name, shown, v, what, files) in DOWNLOADS {
        corral_copy(name, shown, v, tr(what.0, what.1), files[SYSTEM], &mut done);
    }
    ark();
    // The R packages it puts in by itself and couldn't, for the install's ping.
    let r_failed: Vec<&str> = [r_httpgd(), r_nanoparquet(), r_duckdb()].into_iter().flatten().collect();
    uv_step();
    python_ready();
    herdr_plugin(&dest);
    herdr_keys(&dest, &mut done, &mut saved);
    // With the sensitive profile, herdr's checks of herdr.dev stay off.
    crate::profile::sync_herdr(&env::config());
    rprofile_step(&dest, &mut done, &mut saved);
    fresh(&dest, &mut done, &mut saved);
    skill(&dest);
    agent_hooks(&before, &mut done, &mut saved);
    opencode_hook(&dest, &before, &mut done);
    ask_agent(&before, &mut done);
    if reviewer_asked {
        done.set("reviewer_asked", true.into());
    }
    reviewer_step();
    let path_in_rc = path_step(&mut saved);
    theme::apply();
    step(tr("herdr's theme colors in the editor, the console and Mirador", "colores del tema de herdr en el editor, la consola y Mirador"), State::Ok);
    if !in_place || crate::plots::mirador_info().get("version").str() != Some(VERSION) {
        mirador_step(&exe, &dest, VERSION);
    }
    done.set("backups", Value::Arr(saved.iter().map(|b| Value::from(b.as_str())).collect()));
    add_unique(&mut done, "made_folders", missing.iter().filter(|d| d.is_dir()).map(|d| Value::from(d.to_string_lossy().as_ref())));
    env::write_json(&manifest(), &done);

    let (bold, off) = (s.bold, s.off);
    println!("\n{}{}{}{off} {}", s.green, bold, tr("Done.", "Listo."), tr("To get started:", "Para empezar:"));
    let mut n = 1;
    if path_in_rc {
        println!("  {n}. {}", tr("Open a new terminal, so it finds herdr and corral.", "Abre una terminal nueva, para que encuentre herdr y corral."));
        n += 1;
    } else if !on_path(&bin()) {
        // Your shell's file; macOS's own (zsh) only when the shell isn't known.
        let shell = std::env::var("SHELL").unwrap_or_default();
        let rc = if shell.ends_with("zsh") { "~/.zshrc" } else if shell.ends_with("bash") { "~/.bashrc" }
                 else if cfg!(target_os = "macos") { "~/.zshrc" } else { "~/.bashrc" };
        println!("  {n}. {}", trf!("Add {bold}{PATH_LINE}{off} at the end of {rc} and open a new terminal.",
                                   "Agrega {bold}{PATH_LINE}{off} al final de {rc} y abre una terminal nueva."));
        n += 1;
    }
    println!("  {n}. {}", trf!("Go to a project folder and type {bold}corral{off}: herdr opens with the agent, the script, the console (R or Python, as the project is) and the variables.",
                               "Entra a la carpeta de un proyecto y escribe {bold}corral{off}: herdr se abre con el agente, el script, la consola (R o Python, según el proyecto) y las variables."));
    println!("  {}. {}", n + 1, trf!("{bold}ctrl+b space{off} shows every shortcut.", "{bold}ctrl+b space{off} muestra todos los atajos."));
    if before.get("version").str().is_some_and(|v| as_tuple(v) < as_tuple(VERSION)) {
        println!("  {}", trf!("What's new in {VERSION} opens the next time you open Corral; {bold}corral news{off} shows it again.",
                              "Las novedades de la {VERSION} se abren la próxima vez que abras Corral; {bold}corral news{off} las vuelve a mostrar."));
    }
    if let Some(why) = R_NOT_READY.get() {
        println!("  {}", trf!("R isn't ready in Corral yet: {why}. Python and SQL are. To try again: {bold}corral install{off} (what R and rig said: {})",
                              "R todavía no está listo en Corral: {why}. Python y SQL sí. Para reintentarlo: {bold}corral install{off} (lo que dijeron R y rig: {})", short(&r_log())));
    }
    if let Some(cmd) = HTTPGD_LIBS.get() {
        println!("  {}", trf!("For R's plots, httpgd needs some system libraries. Install them, then run {bold}corral install{off}: {bold}{cmd}{off}",
                              "Para los gráficos de R, httpgd necesita unas librerías del sistema. Instálalas y después corre {bold}corral install{off}: {bold}{cmd}{off}"));
    }
    if let Some(how) = option_as_alt(std::env::var("TERM_PROGRAM").ok().as_deref(), std::env::var_os("KITTY_WINDOW_ID").is_some()) {
        println!("  {}", trf!("For the Alt shortcuts, Option has to work as Alt: {how}. Until then, Ctrl+J and Ctrl+L do the same.",
                              "Para los atajos con Alt, Option tiene que funcionar como Alt: {how}. Mientras tanto, Ctrl+J y Ctrl+L hacen lo mismo."));
    }
    let copies: Vec<String> = saved[earlier..].iter().map(|b| short(Path::new(b))).collect();
    if !copies.is_empty() {
        println!("\n{}{}{}{}", s.dim, tr("Copies of the files I changed: ", "Copias de los archivos que cambié: "), copies.join(", "), s.off);
    }
    println!("{}{}{}", s.dim, tr("If something doesn't work: corral doctor. To remove it: corral uninstall.",
                                 "Si algo no anda: corral doctor. Para quitarlo: corral uninstall."), s.off);
    if env::config().get("language").is_null() {
        println!("{}{}{}", s.dim, tr("Corral speaks English; corral config language es switches it to Spanish.",
                                     "Corral habla inglés por defecto; corral config language es lo deja en español."), s.off);
    }
    count_install(before.get("version").str(), in_place, &r_failed);
    tell_weekly_count(before.get("version").str().is_some());
    Ok(())
}

/// One anonymous ping after a successful install, so the project knows how many
/// people install Corral and from which countries: the version, the system (linux or
/// wsl), new install or update (and on an update, the version it replaced), published
/// package or clone, and where it runs in categories (ping_env). The site adds the
/// country from Vercel's geolocation and stores no IP (api/installed.js).
/// telemetry_off() says what turns it off; CORRAL_TELEMETRY_URL points it elsewhere
/// (tests). It waits 5 seconds at most and never fails the install.
fn count_install(previous: Option<&str>, in_place: bool, r_failed: &[&str]) {
    if telemetry_off() {
        return;
    }
    if send_ping(&ping_body(previous, is_wsl(), in_place, &ping_env(), r_failed)) {
        let s = style();
        println!("{}{}{}", s.dim, tr("Counted this install anonymously (version, system, country, the tools it found and any R package that didn't go in). corral config telemetry off turns it off.",
                                     "Conté esta instalación de forma anónima (versión, sistema, país, las herramientas que encontré y los paquetes de R que no se instalaron). corral config telemetry off lo desactiva."), s.off);
    }
}

/// One anonymous ping when the installation stops because something required is
/// missing, so the project learns what keeps people out: which checks failed, by
/// name (herdr, herdr_old, r, r_packages, folder), plus what an install's ping says. The
/// same switches turn it off; `--check` never sends it.
fn count_stop(missing: &[&str], in_place: bool) {
    if telemetry_off() {
        return;
    }
    if send_ping(&stop_body(missing, is_wsl(), in_place, &ping_env())) {
        let s = style();
        println!("\n{}{}{}", s.dim, tr("Counted this stop anonymously (what was missing, version, system, country and the tools it found). CORRAL_NO_TELEMETRY=1 turns it off.",
                                       "Conté esta detención de forma anónima (qué faltó, versión, sistema, país y las herramientas que encontré). CORRAL_NO_TELEMETRY=1 lo desactiva."), s.off);
    }
}

/// One anonymous ping when Corral is uninstalled: the version, the system and
/// published package or clone, so the project sees who leaves, and after which
/// version. The same switches turn it off (the settings stay after uninstalling).
fn count_uninstall(in_place: bool) {
    if telemetry_off() {
        return;
    }
    if send_ping(&uninstall_body(is_wsl(), in_place)) {
        let s = style();
        println!("{}{}{}", s.dim, tr("Counted this uninstall anonymously (version, system and country). CORRAL_NO_TELEMETRY=1 turns it off.",
                                     "Conté esta desinstalación de forma anónima (versión, sistema y país). CORRAL_NO_TELEMETRY=1 lo desactiva."), s.off);
    }
}

/// The install count is off with CORRAL_NO_TELEMETRY=1 or DO_NOT_TRACK=1, or with
/// `corral config telemetry off`, which holds where no .bashrc is read too (an
/// agent's shell, a script), and with the sensitive profile.
pub(crate) fn telemetry_off() -> bool {
    let set = |var: &str| std::env::var(var).is_ok_and(|v| !v.is_empty() && v != "0");
    set("CORRAL_NO_TELEMETRY") || set("DO_NOT_TRACK") || env::config().get("telemetry").str() == Some("off")
        || crate::profile::local_only(None)
}

/// POSTs one ping to the site (api/installed.js): 5 seconds at most, never an error.
fn send_ping(body: &str) -> bool {
    // net: install-count
    let Some(curl) = env::which("curl") else { return false };
    let url = std::env::var("CORRAL_TELEMETRY_URL").unwrap_or_else(|_| "https://corral-term.dev/api/installed".into());
    Command::new(curl)
        .args(["-fsS", "-m", "5", "-X", "POST", "-H", "Content-Type: application/json", "--data", body, &url])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|st| st.success())
}

/// Where Corral runs, in categories that name no person, machine or path: the agent
/// the layout opens, the Ubuntu or Debian release, herdr's version, R's major
/// version, and whether uv is there for the Python console. Unknown values say so.
fn ping_env() -> Vec<(&'static str, String)> {
    let agent = agent_kind(env::config().get("agent").str(), |c| which(c).is_some());
    let distro = linux_codename().filter(|c| (1..=16).contains(&c.len()) && c.chars().all(|ch| ch.is_ascii_lowercase()))
        .unwrap_or_else(|| "other".into());
    let herdr = which("herdr").map(|h| version_of(&h, "--version"))
        .map(|v| if plain_version(&v) { v } else { "unknown".into() }).unwrap_or_else(|| "none".into());
    let r = crate::versions::rscript().or_else(|| which("Rscript")).map(|r| major_minor(&version_of(&r, "--version")))
        .unwrap_or_else(|| "none".into());
    let python = if which("uv").is_some() { "uv" } else { "none" };
    vec![("agent", agent), ("distro", distro), ("herdr", herdr), ("r", r), ("python", python.into())]
}

/// The agent as a category: claude, codex, gemini, opencode, none, or other for any
/// other command. The one chosen (corral config agent), else the first installed.
fn agent_kind(chosen: Option<&str>, installed: impl Fn(&str) -> bool) -> String {
    let cmd = match chosen {
        Some(c) => c.split_whitespace().next().unwrap_or("").rsplit('/').next().unwrap_or("").to_string(),
        None => env::first_agent(installed).unwrap_or("none").to_string(),
    };
    match cmd.as_str() {
        "" | "none" => "none".into(),
        c if env::AGENTS.iter().any(|(a, _)| *a == c) => c.into(),
        _ => "other".into(),
    }
}

/// 0.9.5: digits and dots, two or three parts.
fn plain_version(v: &str) -> bool {
    let parts: Vec<&str> = v.split('.').collect();
    (2..=3).contains(&parts.len()) && parts.iter().all(|p| !p.is_empty() && p.len() <= 4 && p.chars().all(|c| c.is_ascii_digit()))
}

/// 4.6.1 → 4.6; anything else, unknown.
fn major_minor(v: &str) -> String {
    let parts: Vec<&str> = v.split('.').collect();
    if parts.len() >= 2 && plain_version(&format!("{}.{}", parts[0], parts[1])) {
        format!("{}.{}", parts[0], parts[1])
    } else {
        "unknown".into()
    }
}

/// What every ping starts with: the version, the system, its kind and the source.
fn ping_base(kind: &str, wsl: bool, in_place: bool) -> Value {
    json::obj(vec![("version", VERSION.into()), ("system", system_name(wsl).into()),
                   ("kind", kind.into()), ("source", (if in_place { "clone" } else { "release" }).into())])
}

fn system_name(wsl: bool) -> &'static str {
    if wsl { "wsl" } else if cfg!(target_os = "macos") { "macos" } else { "linux" }
}

fn with_env(mut v: Value, envs: &[(&str, String)]) -> Value {
    for (k, val) in envs {
        v.set(k, val.as_str().into());
    }
    v
}

/// The stop ping's JSON: the failed checks' ids, which Corral names itself.
fn stop_body(missing: &[&str], wsl: bool, in_place: bool, envs: &[(&str, String)]) -> String {
    let mut v = ping_base("stopped", wsl, in_place);
    v.set("missing", Value::Arr(missing.iter().map(|m| Value::from(*m)).collect()));
    with_env(v, envs).to_json()
}

/// The uninstall ping's JSON: what every ping says, nothing more.
fn uninstall_body(wsl: bool, in_place: bool) -> String {
    ping_base("uninstall", wsl, in_place).to_json()
}

/// The install ping's JSON. `previous` is the version install.json had, if any: then
/// it is an update, and the ping says which version it replaced when that reads as
/// one (digits and dots only).
fn ping_body(previous: Option<&str>, wsl: bool, in_place: bool, envs: &[(&str, String)], r_failed: &[&str]) -> String {
    let mut v = ping_base(if previous.is_some() { "update" } else { "new" }, wsl, in_place);
    if let Some(from) = previous.filter(|v| !v.is_empty() && v.chars().all(|c| c.is_ascii_digit() || c == '.')) {
        v.set("from", from.into());
    }
    // Which of the R packages it installs by itself didn't go in (httpgd, nanoparquet,
    // duckdb): where installs on Linux get stuck. Only those names.
    if !r_failed.is_empty() {
        v.set("r_failed", Value::Arr(r_failed.iter().map(|p| Value::from(*p)).collect()));
    }
    with_env(v, envs).to_json()
}

// The installer (install.sh) also passes --from, --in-place and --rerun.
fn install_usage() -> &'static str {
    tr("usage: corral install [--check]", "uso: corral install [--check]")
}

/// `corral install [--from FOLDER] [--in-place] [--check] [--rerun COMMAND]`.
pub fn cmd_install(args: &[String]) -> Result<(), String> {
    if env::wants_help(args) {
        println!("{}", install_usage());
        return Ok(());
    }
    let (mut src, mut in_place, mut only_check, mut again) = (None::<PathBuf>, false, false, "corral install".to_string());
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--from" => src = it.next().map(PathBuf::from),
            "--in-place" => in_place = true,
            "--check" => only_check = true,
            "--rerun" => again = it.next().cloned().unwrap_or(again),
            other => return Err(trf!("unknown option {other}\n{}", "opción desconocida {other}\n{}", install_usage())),
        }
    }
    let src = match src {
        Some(s) => std::fs::canonicalize(&s).map_err(|e| format!("{}: {e}", s.display()))?,
        None => {
            in_place = true; // repairing the installed copy
            env::repo()
        }
    };
    let in_place = in_place || std::fs::canonicalize(dest()).ok().as_deref() == Some(src.as_path());
    if only_check {
        let s = style();
        println!("{}Corral {VERSION}{}: {}", s.bold, s.off, tr("what it needs, without changing anything.", "lo que necesita, sin cambiar nada."));
        let ok = report(&checks(in_place, &src), &again, false);
        if !ok {
            std::process::exit(1);
        }
        println!("\n{}{}{} {}{}{}{}", s.green, tr("Everything needed is here.", "Está todo lo necesario."), s.off,
                 tr("To install: ", "Para instalar: "), s.bold, again.replace(" --check", ""), s.off);
        return Ok(());
    }
    install(&src, in_place, &again)
}

// ----------------------------------------------------------------------- update

const REPO: &str = "paulovillarroel/corral-term";
const INSTALL_LINE: &str = "curl -LsSf https://corral-term.dev/install.sh | sh";

fn update_usage() -> &'static str {
    tr("usage: corral update [--check | --previous]", "uso: corral update [--check | --previous]")
}

/// The tag of the latest published version (v0.1.12): where GitHub's "latest"
/// link leads, as the installer finds it.
fn latest_tag() -> Result<String, String> {
    // net: update-check: GitHub's "latest" link, for the daily check and corral update
    let curl = env::which("curl").ok_or(tr("curl isn't installed", "curl no está instalado"))?;
    let url = format!("https://github.com/{REPO}/releases/latest");
    let out = Command::new(curl).args(["-fsSLI", "-o", "/dev/null", "-w", "%{url_effective}", "--max-time", "20", &url])
        .output().map_err(|e| e.to_string())?;
    tag_of(&String::from_utf8_lossy(&out.stdout)).ok_or_else(|| {
        tr("couldn't find out the latest version: is there a connection to github.com?",
           "no pude saber cuál es la última versión: ¿hay conexión con github.com?").into()
    })
}

/// What `tag` brings, for the notice of a newer version: the summary line of its release
/// notes, from the CHANGELOG.md at that tag, read only to 32 KB (the newest section is at
/// the top). None without a connection or a summary.
fn release_summary(tag: &str) -> Option<String> {
    // net: update-check: the start of the newer version's CHANGELOG.md, for its notice
    let curl = env::which("curl")?;
    let url = format!("https://raw.githubusercontent.com/{REPO}/{tag}/CHANGELOG.md");
    let out = Command::new(curl).args(["-fsSL", "-r", "0-32767", "--max-time", "10", &url]).output().ok()?;
    out.status.success().then_some(())?;
    crate::news::summary(&String::from_utf8_lossy(&out.stdout), tag.trim_start_matches('v'))
}

/// `text` in at most `max` characters, cut between words with "…": herdr keeps 240 of a
/// notice's body, and a desktop notification shows a few lines.
fn shortened(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let head: String = text.chars().take(max - 1).collect();
    let cut = head.rfind(' ').filter(|&i| i > max / 2).unwrap_or(head.len());
    format!("{}…", head[..cut].trim_end_matches([' ', ',', ';', ':']))
}

/// "https://github.com/…/releases/tag/v0.1.12" → "v0.1.12".
fn tag_of(url: &str) -> Option<String> {
    let tag = url.trim().rsplit_once("/tag/")?.1;
    is_version(tag.strip_prefix('v')?).then(|| tag.to_string())
}

/// A version as Corral's releases number them: three numbers, "0.3.9".
fn is_version(v: &str) -> bool {
    v.split('.').count() == 3 && v.split('.').all(|n| n.parse::<u32>().is_ok())
}

/// What `corral update` does with the installed version, the latest one and where
/// Corral is installed.
#[derive(Debug, PartialEq)]
enum Next {
    UpToDate,
    Ahead,
    Install,
    FromClone,
}

fn next_step(have: &str, latest: &str, from_clone: bool) -> Next {
    match as_tuple(have).cmp(&as_tuple(latest)) {
        std::cmp::Ordering::Equal => Next::UpToDate,
        std::cmp::Ordering::Greater => Next::Ahead,
        std::cmp::Ordering::Less if from_clone => Next::FromClone,
        std::cmp::Ordering::Less => Next::Install,
    }
}

/// `corral update [--check | --previous]`: install the latest published version, with the
/// same line as the first time, which checks the package's SHA-256 and, with the GitHub
/// CLI, its build provenance. `--check` only says whether there is a newer one, and
/// `--previous` goes back to the version the last update replaced (go_back). A Corral
/// installed from a copy of the repository is updated there, with git: this says how
/// instead of replacing it. From the palette it runs in a popup (`corral _update`), which
/// waits for Enter before closing.
pub fn cmd_update(args: &[String], in_popup: bool) -> Result<(), String> {
    if env::wants_help(args) {
        println!("{}", update_usage());
        return Ok(());
    }
    if let Some(bad) = args.iter().find(|a| !matches!(a.as_str(), "--check" | "--previous")) {
        return Err(trf!("unknown option {bad}\n{}", "opción desconocida {bad}\n{}", update_usage()));
    }
    let (check, back) = (args.iter().any(|a| a == "--check"), args.iter().any(|a| a == "--previous"));
    if check && back {
        return Err(trf!("--check and --previous don't go together\n{}", "--check y --previous no van juntos\n{}", update_usage()));
    }
    // From the palette there is no terminal to show the installation: a popup has one.
    if !in_popup && std::env::var_os("HERDR_PLUGIN_ID").is_some() {
        return crate::vars::open_popup(if check { "update-look" } else if back { "update-previous" } else { "update" }, &[]);
    }
    let result = if back { go_back() } else { update(check) };
    if in_popup {
        if let Err(e) = &result {
            println!("\n{e}");
        }
        println!("\n{}", tr("Press Enter to close.", "Presiona Enter para cerrar."));
        let _ = std::io::stdin().read_line(&mut String::new());
        return Ok(());
    }
    result
}

fn update(check: bool) -> Result<(), String> {
    let s = style();
    let done = env::read_json(&manifest());
    let have = done.get("version").str().unwrap_or(VERSION).to_string();
    // Only a record that says so is a published package; without one, or from a
    // clone, nothing is replaced.
    let from_clone = done.get("in_place") != &Value::Bool(false);
    let tag = latest_tag()?;
    let latest = tag.trim_start_matches('v');
    record_check(latest);
    match next_step(&have, latest, from_clone) {
        Next::UpToDate => {
            println!("{}", trf!("Corral {have} is the latest version.", "Corral {have} es la última versión."));
            Ok(())
        }
        Next::Ahead => {
            println!("{}", trf!("You have Corral {have}, newer than the latest published one ({latest}).",
                                "Tienes Corral {have}, más nuevo que el último publicado ({latest})."));
            Ok(())
        }
        Next::FromClone => {
            let folder = done.get("folder").str().map(String::from).unwrap_or_else(|| env::repo().display().to_string());
            println!("{}", trf!("Corral {latest} is out; you have {have}.", "Salió Corral {latest}; tienes {have}."));
            println!("{}", trf!("This Corral runs from a copy of the repository, so update it there:",
                                "Este Corral corre desde una copia del repositorio, así que actualízalo ahí:"));
            println!("  {}git -C {folder} pull{}\n  {}sh {folder}/install.sh{}", s.bold, s.off, s.bold, s.off);
            Ok(())
        }
        Next::Install if check => {
            println!("{}", trf!("Corral {latest} is out; you have {have}. corral update installs it.",
                                "Salió Corral {latest}; tienes {have}. corral update lo instala."));
            Ok(())
        }
        Next::Install => {
            println!("{}", trf!("Updating Corral {have} to {latest}, with the install line:",
                                "Actualizo Corral {have} a {latest}, con la línea de instalación:"));
            println!("  {}{INSTALL_LINE}{}\n", s.dim, s.off);
            if !install_version(&tag) {
                return Err(trf!("the update didn't finish; Corral {have} is still installed",
                                "la actualización no terminó; sigue instalado Corral {have}"));
            }
            println!("\n{}", tr("Consoles already open keep running the version they started with; the next ones you open use the new one.",
                                "Las consolas ya abiertas siguen con la versión con que partieron; las próximas que abras usan la nueva."));
            Ok(())
        }
    }
}

/// The version `corral update --previous` goes back to: the one the last update replaced
/// (`updated_from` in the install record, written since 0.3.6), while it is older than the
/// installed one. A fresh install has none, and so has one that already went back: its
/// record names the newer version it came from.
fn back_to(record: &Value) -> Option<String> {
    let have = record.get("version").str().unwrap_or(VERSION);
    let from = record.get("updated_from").str().filter(|v| is_version(v))?;
    (as_tuple(from) < as_tuple(have)).then(|| from.to_string())
}

/// back_to for this installation, for the palette: it reads the install record and
/// never asks GitHub.
pub fn previous_version() -> Option<String> {
    back_to(&env::read_json(&manifest()))
}

/// The install line with the version it installs written in, as you would type it.
fn install_line_for(tag: &str) -> String {
    INSTALL_LINE.replace("| sh", &format!("| CORRAL_VERSION={tag} sh"))
}

/// Run the install line for `tag` (v0.3.9) and say whether that version is the one
/// installed now. The line's status is only its sh's: a download that fails before sh reads
/// anything leaves sh an empty script, which succeeds. The install record says what
/// actually happened.
fn install_version(tag: &str) -> bool {
    let ran = Command::new("sh").args(["-c", INSTALL_LINE]).env("CORRAL_VERSION", tag)
        .status().is_ok_and(|st| st.success());
    ran && installed(&env::read_json(&manifest()), tag)
}

/// Whether the install record says `tag` is installed.
fn installed(record: &Value, tag: &str) -> bool {
    record.get("version").str() == Some(tag.trim_start_matches('v'))
}

/// `corral update --previous`: install again the version the last update replaced, for
/// when a new one breaks something you need. It runs the install line with that version
/// (CORRAL_VERSION), so the package is checked as on any install, and that version's own
/// installer puts back the programs it was tested with. `corral update` brings the latest
/// back. A Corral installed from a copy of the repository goes back there, with git.
fn go_back() -> Result<(), String> {
    let s = style();
    let done = env::read_json(&manifest());
    let have = done.get("version").str().unwrap_or(VERSION).to_string();
    let Some(prev) = back_to(&done) else {
        match done.get("updated_from").str().filter(|v| is_version(v)) {
            // It already went back: what it came from is newer.
            Some(from) => println!("{}", trf!("Corral {have} came from {from}, a newer version, so there is nothing earlier to go back to; corral update installs the latest again.",
                                              "Corral {have} vino de la {from}, una versión más nueva, así que no hay una anterior a la que volver; corral update instala de nuevo la última.")),
            None => println!("{}", trf!("Corral {have} has no earlier version to go back to: going back installs the version an update replaced, and this installation didn't come from an update.",
                                        "Corral {have} no tiene una versión anterior a la que volver: volver instala la versión que reemplazó una actualización, y esta instalación no vino de una actualización.")),
        }
        println!("{}", tr("To install a given version, put it in the install line:", "Para instalar una versión dada, ponla en la línea de instalación:"));
        println!("  {}{}{}", s.bold, install_line_for("vX.Y.Z"), s.off);
        println!("{}", trf!("Published versions: https://github.com/{REPO}/releases", "Versiones publicadas: https://github.com/{REPO}/releases"));
        return Ok(());
    };
    if done.get("in_place") != &Value::Bool(false) {
        let folder = done.get("folder").str().map(String::from).unwrap_or_else(|| env::repo().display().to_string());
        println!("{}", trf!("This Corral runs from a copy of the repository, so go back to {prev} there:",
                            "Este Corral corre desde una copia del repositorio, así que vuelve a la {prev} ahí:"));
        println!("  {}git -C {folder} checkout v{prev}{}\n  {}sh {folder}/install.sh{}", s.bold, s.off, s.bold, s.off);
        // A tag leaves the copy on no branch, where git pull doesn't work.
        println!("{}", tr("To come back later, return to your branch first:", "Para volver después, regresa primero a tu rama:"));
        println!("  {}git -C {folder} switch -{}", s.bold, s.off);
        return Ok(());
    }
    let tag = format!("v{prev}");
    println!("{}", trf!("Going back from Corral {have} to {prev}, the version you had before, with the install line:",
                        "Vuelvo de Corral {have} a la {prev}, la versión que tenías antes, con la línea de instalación:"));
    println!("  {}{}{}\n", s.dim, install_line_for(&tag), s.off);
    if !install_version(&tag) {
        return Err(trf!("going back didn't finish; Corral {have} is still installed",
                        "la vuelta no terminó; sigue instalado Corral {have}"));
    }
    // An installer from before 0.5.1 leaves the Mirador that runs as it was.
    if crate::plots::mirador_info().get("version").str() != Some(prev.as_str()) {
        let folder = env::read_json(&manifest()).get("folder").str().map(PathBuf::from).unwrap_or_else(dest);
        mirador_step(&folder.join("rs/target/release/corral"), &folder, &prev);
    }
    println!("\n{}", trf!("Consoles already open keep running {have}; the next ones you open use {prev}. corral update brings back the latest when you want it.",
                          "Las consolas ya abiertas siguen con la {have}; las próximas que abras usan la {prev}. corral update trae de vuelta la última cuando la quieras."));
    Ok(())
}

// ----------------------------------------------------------------------- uninstall

/// `corral uninstall`: take out what the installer added (and the user's own Corral lines it recognizes).
pub fn cmd_uninstall(args: &[String]) -> Result<(), String> {
    let usage = tr("usage: corral uninstall", "uso: corral uninstall");
    if env::wants_help(args) {
        println!("{usage}");
        return Ok(());
    }
    // Nothing else is an option: a typo must not remove Corral.
    if let Some(bad) = args.first() {
        return Err(trf!("unknown option {bad}\n{usage}", "opción desconocida {bad}\n{usage}"));
    }
    let s = style();
    migrate_old_install();
    let done = env::read_json(&manifest());
    let dest = done.get("folder").str().map(PathBuf::from).unwrap_or_else(env::repo);
    let in_place = done.get("in_place") != &Value::Bool(false);
    let created = |k: &str| done.get(k) == &Value::Bool(true);
    let mut saved: Vec<String> = Vec::new();
    let mut fresh_note = false;
    println!("{}", trf!("{}Removing Corral{} from {}", "{}Quitando Corral{} de {}", s.bold, s.off, short(&dest)));
    if which("herdr").is_some() {
        herdr_out(&["plugin", "unlink", "corral"]);
        step(tr("herdr plugin", "plugin de herdr"), State::Ok);
        let path = theme::herdr_config();
        if let Ok(text) = std::fs::read_to_string(&path) {
            let cut = without_keys_block(&text);
            if cut != text {
                if created("herdr_created") && cut.trim().is_empty() {
                    let _ = std::fs::remove_file(&path); // only Corral's lines were there
                } else {
                    backup(&path, &mut saved);
                    let _ = std::fs::write(&path, cut);
                }
                herdr_out(&["server", "reload-config"]);
                step(tr("herdr shortcuts", "atajos de herdr"), State::Ok);
            } else if text.contains("command = \"corral.") {
                step(&trf!("the installer didn't add your Corral shortcuts in {}; delete them by hand",
                           "tus atajos de Corral en {} no los agregó el instalador; bórralos a mano", short(&path)), State::Warn);
            }
        }
    }
    let rp = rprofile();
    if let Ok(text) = std::fs::read_to_string(&rp) {
        let lines: Vec<&str> = text.lines().collect();
        let kept: Vec<&str> = lines.iter().copied().filter(|l| !(l.contains("source(") && l.contains("/r/corral.R"))).collect();
        if kept.len() != lines.len() {
            if !kept.is_empty() || !created("rprofile_created") {
                backup(&rp, &mut saved);
                let _ = std::fs::write(&rp, if kept.is_empty() { String::new() } else { kept.join("\n") + "\n" });
            } else {
                let _ = std::fs::remove_file(&rp); // only Corral's line was there
            }
            step(&short(&rp), State::Ok);
        }
    }
    let cfg = fresh_dir().join("config.json");
    let mut user = std::fs::read_to_string(&cfg).ok().and_then(|t| json::parse(&t).ok()).filter(|v| matches!(v, Value::Obj(_)));
    if user.is_some() && created("fresh_created") {
        backup(&cfg, &mut saved);
        let _ = std::fs::remove_file(&cfg);
        step(&trf!("{}, which Corral had created", "{}, que había creado Corral", short(&cfg)), State::Ok);
        user = None;
    }
    if let Some(user) = user {
        let mut clean = user.clone();
        if let Value::Arr(list) = user.get("keybindings") {
            let ours = done.get("fresh_keys_corral").arr();
            let mut kept: Vec<Value> = list.iter()
                .filter(|b| !b.get("action").str().unwrap_or("").starts_with("corral_") && !ours.contains(b)).cloned().collect();
            for b in done.get("fresh_keys_user").arr() {
                if !kept.contains(b) {
                    kept.push(b.clone());
                }
            }
            clean.set("keybindings", Value::Arr(kept));
        }
        if let Value::Obj(servers) = user.get("lsp") {
            let is_ours = |v: &Value| v.get("command").str() == Some("corral") || v.arr().iter().any(|s| s.get("command").str() == Some("corral"));
            clean.set("lsp", Value::Obj(servers.iter().filter(|(_, v)| !is_ours(v)).cloned().collect()));
        }
        if clean.get("theme").str() == Some("corral") {
            clean.remove("theme");
        }
        drop_status_bar_buttons(&mut clean);
        // Corral's own Air goes with it: R's formatter goes back to the air on your PATH.
        if clean.get("languages").get("r").get("formatter").get("command").str() == Some(env::corral_tool("air").to_string_lossy().as_ref()) {
            set_formatter(&mut clean, "air");
        }
        if clean != user {
            backup(&cfg, &mut saved);
            let _ = std::fs::write(&cfg, clean.to_json_pretty(2));
            step(tr("Corral's shortcuts, buttons, theme and language servers in the editor",
                    "atajos, botones, tema y servidores de lenguaje de Corral en el editor"), State::Ok);
            fresh_note = true;
        }
    }
    remove_agent_hooks(&done, &mut saved);
    let _ = std::fs::remove_file(fresh_dir().join("themes/corral.json"));
    // Where installs put the plugin, and where it would go now.
    let recorded: Vec<PathBuf> = done.get("opencode_plugins").arr().iter().filter_map(|p| p.str().map(PathBuf::from)).collect();
    for at in recorded.into_iter().chain([opencode_dir().join("plugins/corral.js")]) {
        if is_corral_opencode_link(&at) && std::fs::remove_file(&at).is_ok() {
            step(&short(&at), State::Ok);
        }
    }
    for at in [bin().join("corral"), fresh_dir().join("plugins/corral.ts"), claude_dir().join("skills").join(SKILL),
               env::home().join(".agents/skills").join(SKILL), gemini_dir().join("skills").join(SKILL)].into_iter().chain(old_skill_links()) {
        if points_into(&at, &dest) && std::fs::remove_file(&at).is_ok() {
            step(&short(&at), State::Ok);
        }
    }
    for (name, ..) in DOWNLOADS {
        let at = bin().join(name);
        if points_into(&at, &tools()) {
            let _ = std::fs::remove_file(at);
        }
    }
    for (folder, what) in [(tools(), tr("downloaded programs (Fresh, DuckDB, Air)", "programas descargados (Fresh, DuckDB, Air)")),
                           (data().join("corral/ark"), "Ark"),
                           (data().join("corral/jupyter"), tr("Ark's kernel definition", "definición del kernel de Ark"))] {
        if folder.exists() && std::fs::remove_dir_all(&folder).is_ok() {
            step(what, State::Ok);
        }
    }
    let _ = std::fs::remove_dir(data().join("corral")); // only when nothing else is left there
    if !in_place && is_corral_dir(&dest) && std::fs::remove_dir_all(&dest).is_ok() {
        step(&short(&dest), State::Ok);
    }
    remove_empty(&done.get("made_folders").arr().iter().filter_map(|v| v.str().map(PathBuf::from)).collect::<Vec<_>>());
    let _ = std::fs::remove_file(manifest());

    println!("\n{}{}{}{}", s.green, s.bold, tr("Done.", "Listo."), s.off);
    if in_place {
        println!("  {}", trf!("The folder {} is yours (a copy of the repository), so I left it.",
                              "La carpeta {} es tuya (una copia del repositorio), así que la dejé.", short(&dest)));
    }
    println!("  {}", trf!("Your settings and sessions are still in {} and {}; delete them if you're not coming back.",
                          "Tus ajustes y sesiones siguen en {} y {}; bórralos si no vas a volver.",
                          short(&theme::config_home().join("corral")), short(&state().join("corral"))));
    if fresh_note {
        println!("  {}", tr("The editor keeps general settings Corral put there (VS Code-style keys, format on save); \
                             the copy below has your configuration from before.",
                            "El editor conserva ajustes generales que puso Corral (teclado estilo VS Code, formato al guardar); \
                             la copia de abajo tiene tu configuración de antes."));
    }
    if !saved.is_empty() {
        println!("{}{}{}{}", s.dim, tr("Copies of the files I changed: ", "Copias de los archivos que cambié: "),
                 saved.iter().map(|b| short(Path::new(b))).collect::<Vec<_>>().join(", "), s.off);
    }
    count_uninstall(in_place);
    Ok(())
}

/// The folders the installer's files and links go in (the editor's configuration, its
/// plugin and theme, and the skill in each agent's folder), with the folders above them
/// up to your home folder: a link makes any of them that is missing.
fn file_folders() -> Vec<PathBuf> {
    let files = [fresh_dir().join("config.json"), fresh_dir().join("plugins/corral.ts"), fresh_dir().join("themes/corral.json"),
                 opencode_dir().join("plugins/corral.js"),
                 env::home().join(".agents/skills").join(SKILL), claude_dir().join("skills").join(SKILL), gemini_dir().join("skills").join(SKILL)];
    let mut dirs: Vec<PathBuf> = Vec::new();
    for f in files {
        for d in folders_above(&f, &env::home()) {
            if !dirs.contains(&d) {
                dirs.push(d);
            }
        }
    }
    dirs
}

/// The folders holding `file`, from its own up to (not including) `home`; only its own
/// when it isn't under `home`.
fn folders_above(file: &Path, home: &Path) -> Vec<PathBuf> {
    let Some(own) = file.parent() else { return Vec::new() };
    if !own.starts_with(home) {
        return vec![own.to_path_buf()];
    }
    own.ancestors().take_while(|d| *d != home).map(Path::to_path_buf).collect()
}

/// The folders the installer made, deepest first so a parent its child left empty goes
/// too, each only when empty: remove_dir takes no other, so whatever else lives there
/// (your editor's plugins, another agent's skills, a copy of a file Corral changed) stays.
fn remove_empty(dirs: &[PathBuf]) {
    let mut dirs = dirs.to_vec();
    dirs.sort_by_key(|d| std::cmp::Reverse(d.components().count()));
    for d in dirs {
        let _ = std::fs::remove_dir(d);
    }
}

// --------------------------------------------------------- weekly use count

// Once a week at most, opening the workspace sends one anonymous ping that says this
// installation is in use (api/installed.js, kind "active"): the version, the system,
// how long ago Corral was first installed here, in four spans, and on how many days of
// the week before the workspace was opened. It carries no identifier: each
// installation sends one a week, so a week's pings count the installations in use. The
// install count's switches turn it off, and nothing goes before this machine has been
// told about it. Days are counted from 1970-01-01 in UTC, as the site counts them.

/// The count's record on this machine: `first`, the day Corral was first installed
/// here (none when that can't be known); `days`, the days of the last two weeks the
/// workspace was opened, noted since `counting`; `told`, whether Corral said the count
/// exists. Beside it, two marks that only one process can make: today's try
/// (`usage-try-DAY`) and this week's ping that went (`usage-sent-WEEK`).
fn usage_state() -> PathBuf {
    env::state_dir().join("usage.json")
}

/// Today, in days since 1970-01-01 (UTC).
fn today() -> i64 {
    (now_secs() / 86_400) as i64
}

/// The week a day falls in, weeks starting on Monday (1970-01-01 was a Thursday).
fn week_of(day: i64) -> i64 {
    (day + 3).div_euclid(7)
}

/// How long ago Corral was first installed here, in four spans, or unknown.
fn age_span(first: Option<i64>, today: i64) -> &'static str {
    match first.map(|f| today - f) {
        None => "unknown",
        Some(d) if d < 7 => "week",
        Some(d) if d < 30 => "month",
        Some(d) if d < 91 => "quarter",
        Some(_) => "older",
    }
}

/// On how many days of the week before `today`'s the workspace was opened, when the
/// days were noted for that whole week (the first week after an update, they weren't).
fn days_in_week_before(st: &Value, today: i64) -> Option<usize> {
    let before = week_of(today) - 1;
    let monday = before * 7 - 3;
    if st.get("counting").num().is_none_or(|c| c as i64 > monday) {
        return None;
    }
    let mut days: Vec<i64> = st.get("days").arr().iter().filter_map(|d| d.num()).map(|d| d as i64)
        .filter(|d| week_of(*d) == before).collect();
    days.sort_unstable();
    days.dedup();
    Some(days.len())
}

/// Told by Corral (the installer's line), or the count turned on by name: `corral config
/// telemetry on` says what it sends, and from an agent it asks you first.
fn usage_told(st: &Value) -> bool {
    matches!(st.get("told"), Value::Bool(true)) || env::config().get("telemetry").str() == Some("on")
}

/// When Corral was first installed here, for an installation from before the count:
/// when its state folder was made, where the disk keeps that. Nothing otherwise.
fn first_day_on_disk(dir: &Path) -> Option<i64> {
    let made = std::fs::metadata(dir).and_then(|m| m.created()).ok()?;
    Some((made.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() / 86_400) as i64)
}

/// The day an install keeps as the first: today on a new installation; on an update,
/// the day the state folder was made, or none when the disk doesn't say. Later installs
/// and updates leave it.
fn first_day(st: &Value, updated: bool, today: i64, on_disk: Option<i64>) -> Option<i64> {
    if st.get("first").num().is_some() {
        return None;
    }
    if updated { on_disk.filter(|d| *d <= today) } else { Some(today) }
}

/// The installer keeps the day Corral was first installed here, and says once that the
/// weekly count exists, when it is on.
fn tell_weekly_count(updated: bool) {
    let path = usage_state();
    let mut st = env::read_json(&path);
    let mut changed = false;
    if let Some(first) = first_day(&st, updated, today(), first_day_on_disk(&env::state_dir())) {
        st.set("first", (first as f64).into());
        changed = true;
    }
    if !telemetry_off() && !matches!(st.get("told"), Value::Bool(true)) {
        let s = style();
        println!("{}{}{}", s.dim, tr("Once a week, opening the workspace also counts anonymously that Corral is in use (version, system, country, how long it has been installed and on how many days you opened it the week before). corral config telemetry off turns both counts off.",
                                     "Una vez por semana, al abrir el espacio de trabajo, Corral también cuenta de forma anónima que se está usando (versión, sistema, país, hace cuánto está instalado y cuántos días lo abriste la semana anterior). corral config telemetry off apaga ambos conteos."), s.off);
        st.set("told", true.into());
        changed = true;
    }
    if changed {
        env::make_private(&env::state_dir());
        env::write_json(&path, &st);
    }
}

/// With the count off, the days noted so far stop covering the weeks ahead: they go,
/// with the day the noting started, so a week the count was off never reads as one
/// without use. Whether anything went.
fn forget_days(st: &mut Value) -> bool {
    let noted = !st.get("days").is_null() || !st.get("counting").is_null();
    st.remove("days");
    st.remove("counting");
    noted
}

/// The record after opening the workspace on `today`: whether it changed.
fn used_on(st: &mut Value, today: i64) -> bool {
    let noted: Vec<i64> = st.get("days").arr().iter().filter_map(|d| d.num()).map(|d| d as i64).collect();
    let mut days: Vec<i64> = noted.iter().copied().filter(|d| (0..14).contains(&(today - d))).collect();
    if !days.contains(&today) {
        days.push(today);
    }
    let mut changed = days != noted;
    if changed {
        st.set("days", Value::Arr(days.iter().map(|d| Value::from(*d as f64)).collect()));
    }
    if st.get("counting").num().is_none() {
        st.set("counting", (today as f64).into());
        changed = true;
    }
    changed
}

fn sent_mark(dir: &Path, today: i64) -> PathBuf {
    dir.join(format!("usage-sent-{}", week_of(today)))
}

/// Whether this week's ping hasn't gone yet.
fn usage_due(dir: &Path, today: i64) -> bool {
    !sent_mark(dir, today).exists()
}

/// Makes a mark only one process can make (the file is created or it isn't), and
/// removes the older ones of its kind. False when the mark was already there.
pub(crate) fn make_mark(dir: &Path, kind: &str, mark: &Path) -> bool {
    if std::fs::OpenOptions::new().write(true).create_new(true).open(mark).is_err() {
        return false;
    }
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if e.file_name().to_string_lossy().starts_with(kind) && e.path() != mark {
            let _ = std::fs::remove_file(e.path());
        }
    }
    true
}

/// This process's turn to try today: two layouts opened at once try once, and a try
/// that didn't go out waits for the next day.
fn usage_try(dir: &Path, today: i64) -> bool {
    make_mark(dir, "usage-try-", &dir.join(format!("usage-try-{today}")))
}

/// A layout that opened in `folder` calls this. It notes the day, and once a week at
/// most starts `corral _usage-count` on its own, which sends the ping, so the layout
/// never waits for the network. The install count's switches stop it, and so does the
/// sensitive profile, for all your work or for the folder's project.
pub fn note_use(folder: &Path) {
    let path = usage_state();
    if telemetry_off() {
        let mut st = env::read_json(&path);
        if forget_days(&mut st) {
            env::write_json(&path, &st);
        }
        return;
    }
    if crate::profile::local_only(Some(folder)) {
        return;
    }
    let mut st = env::read_json(&path);
    let today = today();
    let dir = env::state_dir();
    if used_on(&mut st, today) {
        // The days you work are yours: a state folder made here is yours only too.
        env::make_private(&dir);
        env::write_json(&path, &st);
    }
    if !usage_told(&st) || !usage_due(&dir, today) || !usage_try(&dir, today) {
        return;
    }
    if let Ok(exe) = std::env::current_exe() {
        let _ = Command::new(exe).arg("_usage-count")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .process_group(0)
            .spawn();
    }
}

/// The weekly ping's JSON: no identifier, nothing about the person, the machine or the work.
fn usage_body(system: &str, age: &str, days: Option<usize>) -> String {
    let mut v = json::obj(vec![("kind", "active".into()), ("version", VERSION.into()), ("system", system.into()), ("age", age.into())]);
    if let Some(d) = days {
        v.set("days", (d as f64).into());
    }
    v.to_json()
}

/// `corral _usage-count`: sends the weekly ping and marks the week when it went. It
/// looks at the switches again, which may have changed since the layout started it,
/// and at the week's mark, which another process may have made.
pub fn cmd_usage_count() -> Result<(), String> {
    let st = env::read_json(&usage_state());
    let (dir, today) = (env::state_dir(), today());
    if telemetry_off() || !usage_told(&st) || !usage_due(&dir, today) {
        return Ok(());
    }
    let first = st.get("first").num().map(|d| d as i64);
    if send_ping(&usage_body(system_name(is_wsl()), age_span(first, today), days_in_week_before(&st, today))) {
        make_mark(&dir, "usage-sent-", &sent_mark(&dir, today));
    }
    Ok(())
}

// ------------------------------------------------------------- new versions

/// How often opening the workspace asks GitHub for the latest version.
const CHECK_EVERY: u64 = 24 * 60 * 60;

fn update_state() -> PathBuf {
    env::state_dir().join("update-check.json")
}

pub(crate) fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Whether a check is due: never asked, a day since, or a clock that went back.
fn check_due(checked: Option<f64>, now: u64) -> bool {
    match checked {
        Some(c) if c >= 0.0 && (c as u64) <= now => now - c as u64 >= CHECK_EVERY,
        _ => true,
    }
}

/// The latest version the daily check found, while it is newer than the Corral you
/// have: the variables pane and the palette show it until you update, since herdr's
/// toast, the other way it is told, is off unless you turn it on (`[ui.toast] delivery`
/// is "off" by default). It reads two small files and never asks GitHub. Nothing with
/// `corral config update_check off`.
pub fn newer_version() -> Option<String> {
    if env::config().get("update_check").str() == Some("off") {
        return None;
    }
    let latest = env::read_json(&update_state()).get("latest").str().map(String::from);
    let installed = env::read_json(&manifest()).get("version").str().map(String::from);
    newer_than_installed(latest.as_deref(), installed.as_deref(), VERSION)
}

/// The line that sums up `version`, as the daily check read it from its release notes
/// when it found that version: None when it couldn't read them, or found another.
pub fn newer_summary(version: &str) -> Option<String> {
    let st = env::read_json(&update_state());
    let summary = st.get("summary");
    (summary.get("version").str() == Some(version)).then(|| summary.get("text").str()).flatten()
        .map(|t| t.chars().filter(|c| !c.is_control()).collect())
}

/// The version installed, as its record says, else this binary's.
pub fn installed_version() -> String {
    env::read_json(&manifest()).get("version").str().unwrap_or(VERSION).to_string()
}

/// Whether Corral was installed from a published package, which corral update replaces.
/// From a copy of the repository (or without a record) it is updated there, with git.
pub fn published() -> bool {
    env::read_json(&manifest()).get("in_place") == &Value::Bool(false)
}

/// `latest` when it is newer than both the installed version and this binary's: the
/// pane that shows it may still be the old binary after `corral update` replaced it.
fn newer_than_installed(latest: Option<&str>, installed: Option<&str>, this: &str) -> Option<String> {
    let latest = latest?;
    let have = installed.map(as_tuple).unwrap_or((0, 0, 0)).max(as_tuple(this));
    (as_tuple(latest) > have).then(|| latest.to_string())
}

/// Whether to tell about `latest`: newer than this corral, and not told yet.
fn worth_telling(have: &str, latest: &str, told: Option<&str>) -> bool {
    as_tuple(latest) > as_tuple(have) && told != Some(latest)
}

/// A look for the latest version that reached GitHub: when (`looked`, which the reminder
/// counts from), and what it found. The daily check and `corral update` (with --check too)
/// both record it; `checked`, the daily check's attempt, also counts toward the next one.
fn record_check(latest: &str) {
    let path = update_state();
    let mut st = env::read_json(&path);
    let now = now_secs() as f64;
    st.set("checked", now.into());
    st.set("looked", now.into());
    st.set("latest", latest.into());
    env::write_json(&path, &st);
}

/// After this many days without a look for a newer version, Corral says so.
const REMIND_AFTER_DAYS: u64 = 30;

/// Days since Corral last looked for a newer version, once they are REMIND_AFTER_DAYS or
/// more: when the daily check doesn't run (the sensitive profile, update_check off) or
/// can't reach GitHub, nothing else would say a newer one is out. Without a look yet, it
/// counts from the installation. It reads two small files and asks nobody.
pub fn check_reminder() -> Option<u64> {
    let installed = std::fs::metadata(manifest()).and_then(|m| m.modified()).ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs());
    // A look that reached GitHub: an attempt that didn't (`checked`) leaves the count.
    let looked = env::read_json(&update_state()).get("looked").num().map(|c| c as u64);
    reminder_days(looked.or(installed), now_secs())
}

fn reminder_days(last: Option<u64>, now: u64) -> Option<u64> {
    let days = now.saturating_sub(last?) / 86_400;
    (days >= REMIND_AFTER_DAYS).then_some(days)
}

/// Opening the workspace in `folder` calls this. At most once a day it starts `corral
/// _update-check` on its own, which asks GitHub, so the layout never waits for the
/// network. `corral config update_check off` stops it, and so does the sensitive
/// profile, for all your work or for the folder's project.
pub fn check_for_update_later(folder: &Path) {
    if env::config().get("update_check").str() == Some("off") || crate::profile::local_only(Some(folder)) {
        return;
    }
    if !check_due(env::read_json(&update_state()).get("checked").num(), now_secs()) {
        return;
    }
    let Ok(exe) = std::env::current_exe() else { return };
    let _ = Command::new(exe).arg("_update-check")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .process_group(0)
        .spawn();
}

/// `corral _update-check`: asks GitHub which version is the latest (the redirect
/// install.sh follows, which sends nothing about you) and, when it is newer than
/// this one and Corral hasn't said so yet, says so once in herdr.
pub fn cmd_update_check() -> Result<(), String> {
    let path = update_state();
    let mut st = env::read_json(&path);
    // First the time, so two layouts opened at once ask only once.
    st.set("checked", (now_secs() as f64).into());
    env::write_json(&path, &st);
    let tag = latest_tag()?;
    let latest = tag.trim_start_matches('v').to_string();
    st.set("latest", latest.as_str().into());
    st.set("looked", (now_secs() as f64).into());
    if worth_telling(VERSION, &latest, st.get("told").str()) {
        // How to get it, and what it brings, from its release notes when they can be read.
        let title = trf!("Corral {latest} is out · ctrl+b space → Update", "Salió Corral {latest} · ctrl+b space → Actualizar");
        let summary = release_summary(&tag);
        // Kept for the offer to update, which shows it without asking GitHub again.
        if let Some(text) = &summary {
            st.set("summary", crate::json::obj(vec![("version", latest.as_str().into()), ("text", text.as_str().into())]));
        }
        let body = summary.map(|s| shortened(&s, 240))
            .unwrap_or_else(|| tr("corral update installs it, or Update in the palette.", "corral update la instala, o Actualizar en la paleta.").into());
        // herdr's toast reaches only those who turned its toasts on (they are off by
        // default); the desktop's notification reaches the rest. Once per version.
        let toast = crate::herdr::call("notification.show", crate::json::obj(vec![
            ("title", title.as_str().into()),
            ("body", body.as_str().into()),
        ]));
        // Recorded before the desktop's wait, so a check stopped there doesn't tell it again.
        if toast.is_ok() {
            st.set("told", latest.as_str().into());
            env::write_json(&path, &st);
        }
        if crate::plots::desktop_notice_shown(&title, &body, std::time::Duration::from_secs(30)) {
            st.set("told", latest.as_str().into());
        }
    }
    env::write_json(&path, &st);
    Ok(())
}

#[cfg(test)]
mod tests {
    /// Quarto in the checklist: with it, its version and what it does; without it, or
    /// with one that doesn't run, a warning among the optional ones with where to read how
    /// to install it, never a blocking one, since Corral doesn't install it.
    #[test]
    fn the_checklist_says_whether_quarto_is_there() {
        let there = super::quarto_check(Some("1.11.9".into()));
        assert!(there.state == super::State::Ok && there.group == "optional" && there.detail.starts_with("1.11.9, ") && there.fix.is_empty(), "{}", there.detail);
        // One that doesn't run, or doesn't say its version, can't run a preview either.
        let broken = super::quarto_check(Some(String::new()));
        assert!(broken.state == super::State::Warn && broken.fix.last().is_some_and(|l| l.ends_with("quarto.html#install")), "{}", broken.detail);
        let missing = super::quarto_check(None);
        assert!(missing.state == super::State::Warn && missing.group == "optional", "{}", missing.detail);
        // Its version only from a --version that worked: a failing one's dotted number isn't one.
        let dir = std::env::temp_dir().join(format!("corral-quarto-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = |name: &str, body: &str| {
            use std::os::unix::fs::PermissionsExt;
            let p = dir.join(name);
            std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            p
        };
        assert_eq!(super::quarto_version(&script("good", "echo 1.11.9")), "1.11.9");
        assert_eq!(super::quarto_version(&script("packaged", "echo 1.11.9+local")), "1.11.9+local");
        assert_eq!(super::quarto_version(&script("glibc", "echo \"version 'GLIBC_2.34' not found\" >&2; exit 1")), "");
        assert_eq!(super::quarto_version(&dir.join("none")), "");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(missing.fix.last().map(String::as_str), Some("  https://corral-term.dev/docs/quarto.html#install"));
    }

    use super::*;

    const HOOK: &str = "/home/u/.local/bin/corral context --agent-start 2>/dev/null || true";

    /// Antigravity's hooks file has a shape of its own, a name for each hook: Corral's goes
    /// in under `corral`, next to herdr's and yours, once, and comes out leaving them as
    /// they were.
    #[test]
    fn antigravitys_hooks_file_gets_corrals_hooks() {
        let herdr = r#"{"herdr":{"PreInvocation":[{"command":"bash '/home/u/.gemini/config/hooks/herdr-agent-state.sh' session","timeout":10,"type":"command"}]}}"#;
        let yours = json::parse(herdr).unwrap();
        let with = with_agy_hooks(&yours).unwrap();
        assert_eq!(with.get("herdr"), yours.get("herdr"));
        let hook = &with.get("corral").get("SessionStart").arr()[0];
        assert_eq!(hook.get("command").str(), Some(agy_hook_command().as_str()));
        assert!(agy_hook_command().contains(" context --agent-start agy 2>/dev/null"), "{}", agy_hook_command());
        assert!(is_agy_hook(hook) && !is_start_hook(hook));
        let turn = &with.get("corral").get("Stop").arr()[0];
        assert!(turn.get("command").str().is_some_and(|c| c.ends_with(" _turn-review agy 2>/dev/null || true")) && turn.get("timeout").num() == Some(360.0));
        assert!(is_agy_hook(turn));
        // An install from before its turns were reviewed gets the one it lacks, and keeps the other.
        let mut before = with.clone();
        let mut only_start = with.get("corral").clone();
        only_start.remove("Stop");
        before.set("corral", only_start);
        assert_eq!(with_agy_hooks(&before).as_ref(), Some(&with));
        assert_eq!(with_agy_hooks(&with).as_ref(), Some(&with), "once");
        assert_eq!(without_corral_hooks(&with), yours);
        assert_eq!(without_corral_hooks(&with_agy_hooks(&Value::obj()).unwrap()), Value::obj());
        // An earlier install's goes; one turned off stays off, and goes with Corral.
        let old = json::parse(r#"{"corral":{"enabled":false,"SessionStart":[{"command":"/old/corral context --agent-start agy"}]}}"#).unwrap();
        assert_eq!(without_corral_hooks(&old), Value::obj());
        let renewed = with_agy_hooks(&old).unwrap();
        assert_eq!(renewed.get("corral").get("enabled"), &Value::Bool(false));
        assert_eq!(renewed.get("corral").get("SessionStart").arr().iter().map(|h| h.get("command").str()).collect::<Vec<_>>(), [Some(agy_hook_command().as_str())]);
        let mut off = with_agy_hooks(&Value::obj()).unwrap();
        let mut entry = off.get("corral").clone();
        entry.set("enabled", false.into());
        off.set("corral", entry);
        assert_eq!(with_agy_hooks(&off), Some(off));
        // A hook of yours with that name keeps what it does.
        let named = json::parse(r#"{"corral":{"Stop":[{"command":"say done"}],"SessionStart":[{"command":"echo hi"}]}}"#).unwrap();
        let both = with_agy_hooks(&named).unwrap();
        assert_eq!((both.get("corral").get("SessionStart").arr().len(), both.get("corral").get("Stop").arr().len()), (2, 2));
        assert_eq!(without_corral_hooks(&both), named);
        // No room for it: the file is left alone.
        for odd in ["[]", r#"{"corral":[]}"#, r#"{"corral":{"SessionStart":"x"}}"#, r#"{"corral":{"Stop":{}}}"#] {
            assert_eq!(with_agy_hooks(&json::parse(odd).unwrap()), None, "{odd}");
        }
        // The other agents' files hold none of these, and nothing of theirs is taken for one.
        let claude = with_start_hook(&Value::obj(), HOOK, false);
        assert_eq!(without_agy_hooks(&claude, is_agy_hook), claude);
    }

    /// Corral's start hook goes in next to yours, once, and comes out leaving yours as it was.
    #[test]
    fn the_start_hook_joins_your_hooks_once_and_leaves_them_as_they_were() {
        let yours = json::parse(r#"{"model":"opus","hooks":{"SessionStart":[{"matcher":"startup","hooks":[{"type":"command","command":"echo hi"}]}],
                                     "PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"check.sh"}]}]},"cleanupPeriodDays":30}"#).unwrap();
        assert!(hooks_shape_ok(&yours));
        let with = with_start_hook(&yours, HOOK, false);
        let starts = with.get("hooks").get("SessionStart").arr();
        assert_eq!(starts.len(), 2, "yours, then Corral's in a group of its own");
        assert_eq!(starts[0], yours.get("hooks").get("SessionStart").arr()[0]);
        assert!(starts[1].get("matcher").is_null(), "no matcher: startup, resume, clear and compact alike");
        assert_eq!(starts[1].get("hooks").arr()[0].get("command").str(), Some(HOOK));
        assert_eq!(with.get("hooks").get("PreToolUse"), yours.get("hooks").get("PreToolUse"));
        assert_eq!((with.get("model"), with.get("cleanupPeriodDays")), (yours.get("model"), yours.get("cleanupPeriodDays")));
        assert!(with.to_json_pretty(2).contains("\"cleanupPeriodDays\": 30"), "numbers stay numbers");
        // Installing again changes nothing; out again gives back exactly yours.
        assert_eq!(with_start_hook(&with, HOOK, false), with);
        assert_eq!(without_start_hook(&with), yours);
        assert_eq!(without_start_hook(&yours), yours, "nothing of Corral's: untouched");
    }

    #[test]
    fn the_start_hook_replaces_an_older_one_and_leaves_no_empty_hooks() {
        // From an install in another folder: replaced, not added twice.
        let old = with_start_hook(&Value::obj(), "'/old place/corral' context --agent-start", false);
        let new = with_start_hook(&old, HOOK, false);
        let commands: Vec<&str> = new.get("hooks").get("SessionStart").arr().iter()
            .flat_map(|g| g.get("hooks").arr().iter()).filter_map(|h| h.get("command").str()).collect();
        assert_eq!(commands, [HOOK]);
        // A file with only Corral's hook comes back empty: uninstalling then removes it if Corral made it.
        assert_eq!(without_start_hook(&new), Value::obj());
        // Corral's hook sharing a group with one of yours: only Corral's goes.
        let shared = json::parse(&format!(r#"{{"hooks":{{"SessionStart":[{{"hooks":[{{"type":"command","command":"echo hi"}},{{"type":"command","command":"{HOOK}"}}]}}]}}}}"#)).unwrap();
        let left = without_start_hook(&shared);
        assert_eq!(left.get("hooks").get("SessionStart").arr()[0].get("hooks").arr().len(), 1);
        assert_eq!(left.get("hooks").get("SessionStart").arr()[0].get("hooks").arr()[0].get("command").str(), Some("echo hi"));
    }

    /// The end-of-turn hook goes in each agent's own event with time for a review, once,
    /// next to yours; an older one is replaced, and uninstalling takes both of Corral's out.
    #[test]
    fn the_turn_hook_goes_in_each_agent_s_event() {
        let yours = json::parse(r#"{"model":"opus","hooks":{"Stop":[{"hooks":[{"type":"command","command":"say done"}]}]}}"#).unwrap();
        let claude = with_turn_hook(&yours, "Claude Code");
        let stops = claude.get("hooks").get("Stop").arr();
        assert_eq!(stops.len(), 2, "{}", claude.to_json());
        assert_eq!(stops[0], yours.get("hooks").get("Stop").arr()[0]);
        let ours = &stops[1].get("hooks").arr()[0];
        assert!(ours.get("command").str().is_some_and(|c| c.ends_with(" _turn-review claude 2>/dev/null || true")) && ours.get("timeout").num() == Some(360.0));
        assert!(is_turn_hook(ours));
        assert_eq!(with_turn_hook(&claude, "Claude Code"), claude, "once");
        let gemini = with_turn_hook(&Value::obj(), "Gemini CLI");
        let g = &gemini.get("hooks").get("AfterAgent").arr()[0].get("hooks").arr()[0];
        assert!(g.get("name").str() == Some("corral-turn-review") && g.get("timeout").num() == Some(360_000.0)
                && g.get("command").str().is_some_and(|c| c.contains("_turn-review gemini")));
        assert!(with_turn_hook(&Value::obj(), "Codex").get("hooks").get("Stop").arr()[0].get("hooks").arr()[0]
                .get("command").str().is_some_and(|c| c.contains("_turn-review codex")));
        // An older install's goes; yours and the start hook stay until uninstalling.
        let old = json::parse(r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"'/old place/corral' _turn-review claude"}]}]}}"#).unwrap();
        let new = with_turn_hook(&old, "Claude Code");
        assert_eq!(new.get("hooks").get("Stop").arr().len(), 1);
        assert!(!new.to_json().contains("old place"));
        let both = with_turn_hook(&with_start_hook(&yours, HOOK, false), "Claude Code");
        assert_eq!(without_corral_hooks(&both), yours);
        for not_ours in ["say _turn-review claude", "corral _turn-review someone", "corral review x"] {
            assert!(!is_turn_hook(&json::obj(vec![("command", not_ours.into())])), "{not_ours}");
        }
        assert!(!hooks_shape_ok(&json::parse(r#"{"hooks":{"Stop":{"command":"x"}}}"#).unwrap()));
    }

    /// The hook before a shell command goes in each agent's own event, matching only its
    /// shell tool, once, next to yours; uninstalling takes it out with the others.
    #[test]
    fn the_shell_check_goes_before_each_agent_s_shell_tool() {
        let yours = json::parse(r#"{"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"check.sh"}]}]}}"#).unwrap();
        let claude = with_gate_hook(&yours, "Claude Code");
        let pre = claude.get("hooks").get("PreToolUse").arr();
        assert_eq!(pre.len(), 2, "{}", claude.to_json());
        assert_eq!(pre[0], yours.get("hooks").get("PreToolUse").arr()[0]);
        assert_eq!(pre[1].get("matcher").str(), Some("Bash"));
        let ours = &pre[1].get("hooks").arr()[0];
        assert!(ours.get("command").str().is_some_and(|c| c.ends_with(" _shell-check claude 2>/dev/null || true")) && ours.get("timeout").num() == Some(330.0));
        assert!(is_gate_hook(ours) && !is_turn_hook(ours));
        assert_eq!(with_gate_hook(&claude, "Claude Code"), claude, "once");
        let gemini = with_gate_hook(&Value::obj(), "Gemini CLI");
        let g = &gemini.get("hooks").get("BeforeTool").arr()[0];
        assert_eq!(g.get("matcher").str(), Some("run_shell_command"));
        assert!(g.get("hooks").arr()[0].get("name").str() == Some("corral-shell-check") && g.get("hooks").arr()[0].get("timeout").num() == Some(330_000.0));
        assert!(with_gate_hook(&Value::obj(), "Codex").get("hooks").get("PreToolUse").arr()[0].get("hooks").arr()[0]
                .get("command").str().is_some_and(|c| c.contains("_shell-check codex")));
        let all = with_gate_hook(&with_turn_hook(&with_start_hook(&yours, HOOK, false), "Claude Code"), "Claude Code");
        assert_eq!(without_corral_hooks(&all), yours);
        for not_ours in ["check.sh _shell-check claude", "corral _shell-check someone", "corral _turn-review claude"] {
            assert!(!is_gate_hook(&json::obj(vec![("command", not_ours.into())])), "{not_ours}");
        }
        assert!(!hooks_shape_ok(&json::parse(r#"{"hooks":{"PreToolUse":{"command":"x"}}}"#).unwrap()));
    }

    /// Claude Code's task list goes on in its `env`, next to your variables, and only there;
    /// a value of yours stays, and taking it out gives back exactly your file.
    #[test]
    fn the_task_list_goes_on_in_claude_code_unless_you_set_it() {
        let yours = json::parse(r#"{"model":"opus","env":{"FOO":"bar"}}"#).unwrap();
        for cfg in [&yours, &Value::obj()] {
            let on = with_task_list(cfg, "Claude Code");
            assert_eq!(on.get("env").get(TASK_LIST).str(), Some("1"));
            assert_eq!(on.get("env").get("FOO"), cfg.get("env").get("FOO"));
            assert_eq!(with_task_list(&on, "Claude Code"), on, "once");
            assert_eq!(&without_task_list(&on), cfg);
        }
        for kept in [r#"{"env":{"CLAUDE_CODE_ENABLE_TODO_TOOLS":"0"}}"#, r#"{"env":"odd"}"#] {
            let kept = json::parse(kept).unwrap();
            assert_eq!(with_task_list(&kept, "Claude Code"), kept);
            assert_eq!(without_task_list(&kept), kept);
        }
        for other in ["Codex", "Gemini CLI"] {
            assert_eq!(with_task_list(&yours, other), yours, "{other}");
        }
    }

    #[test]
    fn the_start_hook_has_a_name_for_gemini_and_leaves_odd_shapes_alone() {
        let gemini = with_start_hook(&Value::obj(), HOOK, true);
        assert_eq!(gemini.get("hooks").get("SessionStart").arr()[0].get("hooks").arr()[0].get("name").str(), Some("corral"));
        assert_eq!(with_start_hook(&gemini, HOOK, true), gemini);
        // Hooks Corral can't add to without losing something: left alone.
        for odd in [r#"{"hooks":"off"}"#, r#"{"hooks":{"SessionStart":{"command":"x"}}}"#, r#"[1,2]"#] {
            assert!(!hooks_shape_ok(&json::parse(odd).unwrap()), "{odd}");
        }
        assert!(hooks_shape_ok(&Value::obj()));
        let start = |c: &str| is_start_hook(&json::obj(vec![("command", c.into())]));
        for ours in ["corral context --agent-start", HOOK, "/home/u/.local/bin/corral context --agent-start",
                     "'/old place/corral' context --agent-start", "'/Users/o'\"'\"'neil/bin/corral' context --agent-start 2>/dev/null || true"] {
            assert!(start(ours), "{ours}");
        }
        for yours in ["corral context --json", "echo 'Use corral context --agent-start'; ~/bin/session-setup",
                      "echo /x/corral context --agent-start", "~/bin/setup.sh && corral context --agent-start",
                      "'a'; rm x; '/b/corral' context --agent-start", "/usr/bin/notcorral context --agent-start"] {
            assert!(!start(yours), "{yours}");
        }
    }

    /// A hook that already runs Corral's command stays where you put it; only older ones go.
    #[test]
    fn your_own_placing_of_the_start_hook_is_kept() {
        let yours = json::parse(&format!(r#"{{"hooks":{{"SessionStart":[{{"matcher":"startup","hooks":[{{"type":"command","command":"{HOOK}","timeout":5}}]}}]}}}}"#)).unwrap();
        assert_eq!(with_start_hook(&yours, HOOK, false), yours, "matcher and timeout kept, nothing added");
        // An older one beside it goes; yours stays as it is.
        let mut both = yours.clone();
        let mut starts = both.get("hooks").get("SessionStart").arr().to_vec();
        starts.push(with_start_hook(&Value::obj(), "'/old place/corral' context --agent-start", false).get("hooks").get("SessionStart").arr()[0].clone());
        let mut hooks = both.get("hooks").clone();
        hooks.set("SessionStart", Value::Arr(starts));
        both.set("hooks", hooks);
        assert_eq!(with_start_hook(&both, HOOK, false), yours);
    }

    #[test]
    fn codex_hooks_in_toml_are_found_in_every_form() {
        for has in ["[hooks]", "[ hooks ]", "[hooks.SessionStart]", "[[hooks.SessionStart]]", "[[ hooks . SessionStart ]]",
                    "[\"hooks\"]", "hooks = { SessionStart = [] }", "hooks.SessionStart = []", "model = \"o4\"\n  [hooks]"] {
            assert!(toml_has_hooks(has), "{has}");
        }
        for not in ["", "model = \"o4\"", "[hooks_extra]", "[features]\nhooks = true", "# [hooks]", "[mcp_servers.hooks]", "hooksy = 1"] {
            assert!(!toml_has_hooks(not), "{not}");
        }
    }

    /// Settings are replaced whole: their mode stays, a symlink stays one, and an edit
    /// made after Corral read them isn't written over.
    #[test]
    fn agent_settings_are_written_whole_keeping_mode_and_symlink() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("corral-settings-{}", env::random_hex(4)));
        std::fs::create_dir_all(&dir).unwrap();
        let real = dir.join("real.json");
        std::fs::write(&real, "{}\n").unwrap();
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o640)).unwrap();
        let link = dir.join("settings.json");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        write_settings(&link, Some("{}\n"), "{\"a\": 1}\n").unwrap();
        assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink(), "still a symlink");
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "{\"a\": 1}\n");
        assert_eq!(std::fs::metadata(&real).unwrap().permissions().mode() & 0o777, 0o640);
        // Changed since it was read: left as it is.
        assert!(write_settings(&link, Some("{}\n"), "{\"b\": 2}\n").is_err());
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "{\"a\": 1}\n");
        // A new file: readable only by you, and no temporary file left.
        let new = dir.join("hooks.json");
        write_settings(&new, None, "{}\n").unwrap();
        assert_eq!(std::fs::metadata(&new).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 3);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A status bar you arranged keeps its order: Corral only adds its buttons to it.
    #[test]
    fn your_status_bar_gets_the_buttons_and_keeps_its_order() {
        let ours = json::parse(include_str!("../../fresh/config.json")).unwrap();
        let bar = |cfg: &Value, side: &str| -> Vec<String> {
            cfg.get("editor").get("status_bar").get(side).arr().iter().filter_map(|v| v.str().map(String::from)).collect()
        };
        // Yours: no trust chip, the palette first on the right, and a button Corral no longer has.
        let user = json::parse(r#"{"editor": {"status_bar": {"left": ["{cursor}", "{corral:chunk}", "{messages}"], "right": ["{palette}", "{lsp}"]}}}"#).unwrap();
        let mut mine = ours.clone();
        keep_status_bar(&user, &mut mine);
        let merged = merge(&user, &mine);
        assert_eq!(bar(&merged, "left"), ["{corral:run}", "{corral:file}", "{cursor}", "{messages}"]);
        assert_eq!(bar(&merged, "right"), ["{corral:keys}", "{palette}", "{lsp}"]);
        // Installing again changes nothing.
        let mut again = ours.clone();
        keep_status_bar(&merged, &mut again);
        assert_eq!(merge(&merged, &again), merged);
        // Without lists of your own, Corral's.
        let mut mine = ours.clone();
        keep_status_bar(&json::parse("{}").unwrap(), &mut mine);
        assert_eq!(bar(&mine, "right"), bar(&ours, "right"));
        // A button you moved to the other side stays where you put it, once.
        let user = json::parse(r#"{"editor": {"status_bar": {"left": ["{cursor}"], "right": ["{lsp}", "{corral:run}", "{palette}"]}}}"#).unwrap();
        let mut mine = ours.clone();
        keep_status_bar(&user, &mut mine);
        let merged = merge(&user, &mine);
        assert_eq!(bar(&merged, "left"), ["{corral:file}", "{cursor}"]);
        assert_eq!(bar(&merged, "right"), ["{lsp}", "{corral:run}", "{corral:keys}", "{palette}"]);
        // With only one list of yours, Corral's other one leaves out the button you placed.
        let user = json::parse(r#"{"editor": {"status_bar": {"left": ["{corral:keys}", "{cursor}"]}}}"#).unwrap();
        let mut mine = ours.clone();
        keep_status_bar(&user, &mut mine);
        let merged = merge(&user, &mine);
        assert_eq!(bar(&merged, "left"), ["{corral:keys}", "{corral:run}", "{corral:file}", "{cursor}"]);
        assert!(!bar(&merged, "right").contains(&"{corral:keys}".to_string()), "{:?}", bar(&merged, "right"));
        assert!(bar(&merged, "right").contains(&"{palette}".to_string()));
        // Fresh reads an element with braces or without: yours keep their spelling.
        let user = json::parse(r#"{"editor": {"status_bar": {"left": ["cursor"], "right": ["corral:run", "palette"]}}}"#).unwrap();
        let mut mine = ours.clone();
        keep_status_bar(&user, &mut mine);
        let merged = merge(&user, &mine);
        assert_eq!(bar(&merged, "left"), ["{corral:file}", "cursor"]);
        assert_eq!(bar(&merged, "right"), ["corral:run", "{corral:keys}", "palette"]);
    }

    /// Uninstalling takes Corral's buttons out of the status bar and leaves the rest of your lists.
    #[test]
    fn uninstalling_takes_the_buttons_out_of_the_status_bar() {
        let mut cfg = json::parse(r#"{"theme": "x", "editor": {"line_wrap": true, "status_bar": {"left": ["{corral:run}", "{cursor}"], "right": ["{lsp}", "corral:keys"]}}}"#).unwrap();
        drop_status_bar_buttons(&mut cfg);
        assert_eq!(cfg.to_json(), r#"{"theme":"x","editor":{"line_wrap":true,"status_bar":{"left":["{cursor}"],"right":["{lsp}"]}}}"#);
        let mut plain = json::parse(r#"{"editor": {"line_wrap": true}}"#).unwrap();
        let before = plain.clone();
        drop_status_bar_buttons(&mut plain);
        assert_eq!(plain, before);
    }

    /// Fresh comes as a .tar.xz on macOS: the program comes out of its folder in the package.
    #[test]
    fn a_program_comes_out_of_a_tar_xz() {
        let dir = std::env::temp_dir().join(format!("corral-test-xz-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("fresh-editor-aarch64-apple-darwin")).unwrap();
        std::fs::write(dir.join("fresh-editor-aarch64-apple-darwin/fresh"), b"the program").unwrap();
        std::fs::write(dir.join("fresh-editor-aarch64-apple-darwin/README.md"), b"not it").unwrap();
        let made = Command::new("tar").args(["-cJf", "package.tar.xz", "fresh-editor-aarch64-apple-darwin"]).current_dir(&dir).status().unwrap();
        assert!(made.success());
        let data = std::fs::read(dir.join("package.tar.xz")).unwrap();
        assert_eq!(tar_xz_member(&data, "fresh").as_deref(), Some(&b"the program"[..]));
        assert_eq!(tar_xz_member(&data, "missing"), None);
        assert_eq!(tar_xz_member(b"not a package", "fresh"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Fresh's R formatter points at Corral's Air, and back at air on uninstall; a
    /// configuration without one is left as it is.
    #[test]
    fn fresh_formats_r_with_corrals_air() {
        let mut cfg = json::parse(r#"{"theme":"dark","languages":{"r":{"formatter":{"command":"air","args":["format"]}}}}"#).unwrap();
        set_formatter(&mut cfg, "/home/me/.local/share/corral/tools/bin/air");
        assert_eq!(cfg.get("languages").get("r").get("formatter").get("command").str(), Some("/home/me/.local/share/corral/tools/bin/air"));
        assert_eq!(cfg.get("languages").get("r").get("formatter").get("args").arr().len(), 1);
        assert_eq!(cfg.get("theme").str(), Some("dark"));
        let mut none = json::parse(r#"{"theme":"dark"}"#).unwrap();
        set_formatter(&mut none, "/x/air");
        assert_eq!(none, json::parse(r#"{"theme":"dark"}"#).unwrap());
    }

    /// An update from before the balanced default keeps every request asking; a new
    /// installation, or settings that chose, are left as they are.
    #[test]
    fn an_update_keeps_its_approvals() {
        let old = json::parse(r#"{"version":"0.3.2"}"#).unwrap();
        assert!(keeps_ask(&old, &json::parse("{}").unwrap()));
        assert!(!keeps_ask(&old, &json::parse(r#"{"agents":"on"}"#).unwrap()), "a choice stays");
        assert!(!keeps_ask(&Value::obj(), &json::parse("{}").unwrap()), "a new installation starts balanced");
        // A reinstall or update of an installation that started balanced stays balanced.
        let balanced = json::parse(r#"{"version":"0.3.3","agents_default":"balanced"}"#).unwrap();
        assert!(!keeps_ask(&balanced, &json::parse("{}").unwrap()), "a balanced install turned to ask");
    }

    /// The record keeps where an update came from, through a repair of the same
    /// version; a fresh install has nothing to show news since.
    #[test]
    fn an_update_records_the_version_it_came_from() {
        let before = |s: &str| json::parse(s).unwrap();
        assert_eq!(updated_from(&before(r#"{"version":"0.3.5"}"#), "0.3.6"), Some("0.3.5"));
        assert_eq!(updated_from(&before(r#"{"version":"0.3.6","updated_from":"0.3.5"}"#), "0.3.6"), Some("0.3.5"));
        assert_eq!(updated_from(&before(r#"{"version":"0.3.6","updated_from":"0.3.4"}"#), "0.3.7"), Some("0.3.6"));
        assert_eq!(updated_from(&Value::obj(), "0.3.6"), None);
        assert_eq!(updated_from(&before(r#"{"version":"0.3.6"}"#), "0.3.6"), None);
    }

    /// corral update --previous goes back to the version the last update replaced, and only
    /// to an older one: after going back, the record names the newer version it came from.
    #[test]
    fn going_back_takes_the_version_an_update_replaced() {
        let record = |s: &str| json::parse(s).unwrap();
        assert_eq!(back_to(&record(r#"{"version":"0.3.10","updated_from":"0.3.9"}"#)).as_deref(), Some("0.3.9"));
        // Compared as numbers: 0.3.10 is newer than 0.3.9.
        assert_eq!(back_to(&record(r#"{"version":"0.4.0","updated_from":"0.3.10"}"#)).as_deref(), Some("0.3.10"));
        assert_eq!(back_to(&record(r#"{"version":"0.3.9","updated_from":"0.3.10"}"#)), None, "already went back");
        assert_eq!(back_to(&record(r#"{"version":"0.3.9"}"#)), None, "a fresh install");
        assert_eq!(back_to(&record(r#"{"version":"0.3.9","updated_from":"0.3.9"}"#)), None);
        // Only a version as releases number them reaches the install line.
        for odd in ["0.3", "0.3.x", "0.3.8; rm -rf ~", "v0.3.8", ""] {
            assert_eq!(back_to(&record(&format!(r#"{{"version":"0.3.9","updated_from":"{odd}"}}"#))), None, "{odd}");
        }
        assert_eq!(install_line_for("v0.3.8"), "curl -LsSf https://corral-term.dev/install.sh | CORRAL_VERSION=v0.3.8 sh");
        // Done only when the record names the version asked for: a download that failed
        // left sh nothing to run, and the old version.
        assert!(installed(&record(r#"{"version":"0.3.8","updated_from":"0.3.9"}"#), "v0.3.8"));
        assert!(!installed(&record(r#"{"version":"0.3.9","updated_from":"0.3.8"}"#), "v0.3.8"));
        assert!(!installed(&Value::obj(), "v0.3.8"));
    }

    /// A program of yours gets the command that updates it, by where it lives.
    #[test]
    fn your_programs_update_the_way_they_were_installed() {
        let at = |p: &str| update_hint(p.rsplit('/').next().unwrap(), Path::new(p));
        assert_eq!(at("/home/me/.local/share/uv/tools/air-formatter/bin/air").as_deref(), Some("uv tool upgrade air-formatter"));
        assert_eq!(at("/home/me/.duckdb/cli/1.5.6/duckdb").as_deref(), Some("curl https://install.duckdb.org | sh"));
        assert_eq!(at("/home/me/.cargo/bin/fresh").as_deref(), Some("cargo install fresh-editor"));
        assert_eq!(at("/opt/homebrew/Cellar/duckdb/1.5.6/bin/duckdb").as_deref(), Some("brew upgrade duckdb"));
        assert_eq!(at("/opt/homebrew/Cellar/fresh-editor/0.4.3/bin/fresh").as_deref(), Some("brew upgrade fresh-editor"));
        assert_eq!(at("/home/me/.local/share/pipx/venvs/visidata/bin/vd").as_deref(), Some("pipx upgrade visidata"));
        assert_eq!(at("/usr/local/bin/fresh"), None);
    }

    /// Uninstalling takes the folders it made once they are empty, a parent its child left
    /// empty too, in whatever order they were recorded, and leaves one that still holds
    /// something of yours.
    #[test]
    fn uninstalling_leaves_no_empty_folders_of_its_own() {
        let dir = std::env::temp_dir().join(format!("corral-test-empty-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (ours, theirs) = (dir.join(".agents/skills"), dir.join(".claude/skills"));
        std::fs::create_dir_all(&ours).unwrap();
        std::fs::create_dir_all(theirs.join("their-skill")).unwrap();
        remove_empty(&[dir.join(".agents"), theirs.clone(), ours.clone()]);
        assert!(!dir.join(".agents").exists(), "an empty folder of Corral's stayed");
        assert!(theirs.join("their-skill").is_dir(), "a folder with something of yours went");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Corral's opencode plugin goes in where nothing is, replaces a link of an earlier
    /// copy of Corral's, and leaves a file of yours with its name alone.
    #[test]
    fn the_opencode_plugin_never_replaces_yours() {
        let dir = std::env::temp_dir().join(format!("corral-test-opencode-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (src, old) = (dir.join("new/opencode/plugins/corral.js"), dir.join("old/opencode/plugins/corral.js"));
        for f in [&src, &old] {
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, "export const CorralStartHook = async () => ({});\n").unwrap();
        }
        let at = dir.join("config/opencode/plugins/corral.js");
        assert_eq!(link_opencode_plugin(&old, &at), Some(Ok(())));
        assert_eq!(link_opencode_plugin(&src, &at), Some(Ok(())));
        assert_eq!(std::fs::read_link(&at).unwrap(), src, "the earlier copy's link stayed");
        std::fs::remove_file(&at).unwrap();
        std::fs::write(&at, "// mine\n").unwrap();
        assert_eq!(link_opencode_plugin(&src, &at), None);
        assert_eq!(std::fs::read_to_string(&at).unwrap(), "// mine\n", "a file of yours changed");
        assert!(!is_corral_opencode_link(&at), "uninstalling would take yours");
        // A link of Corral's whose copy is gone is still Corral's to take out; one of yours elsewhere isn't.
        std::fs::remove_file(&at).unwrap();
        symlink(dir.join("gone/opencode/plugins/corral.js"), &at).unwrap();
        assert!(is_corral_opencode_link(&at));
        std::fs::remove_file(&at).unwrap();
        symlink(dir.join("mine/plugin.js"), &at).unwrap();
        assert!(!is_corral_opencode_link(&at));
        assert_eq!(link_opencode_plugin(&src, &at), None);
        // Installed under one config folder, then another: both stay in the record while
        // they hold Corral's link, so uninstall finds both; one that no longer does drops out.
        let other = dir.join("other/opencode/plugins/corral.js");
        assert_eq!(link_opencode_plugin(&src, &other), Some(Ok(())));
        let first = json::obj(vec![("opencode_plugins", opencode_places(&Value::obj(), Some(&other)))]);
        let next = dir.join("config2/opencode/plugins/corral.js");
        assert_eq!(link_opencode_plugin(&src, &next), Some(Ok(())));
        let places = opencode_places(&first, Some(&next));
        let shown: Vec<&str> = places.arr().iter().filter_map(|p| p.str()).collect();
        assert_eq!(shown, [other.to_str().unwrap(), next.to_str().unwrap()]);
        std::fs::remove_file(&other).unwrap();
        assert_eq!(opencode_places(&json::obj(vec![("opencode_plugins", places)]), None).arr().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The folders a file of Corral's needs, up to the home folder and never it or above;
    /// outside it, only the file's own folder.
    #[test]
    fn the_folders_a_file_needs_stop_at_home() {
        let home = Path::new("/home/u");
        assert_eq!(folders_above(Path::new("/home/u/.claude/skills/corral"), home),
                   vec![PathBuf::from("/home/u/.claude/skills"), PathBuf::from("/home/u/.claude")]);
        assert_eq!(folders_above(Path::new("/home/u/corral"), home), Vec::<PathBuf>::new());
        assert_eq!(folders_above(Path::new("/opt/claude/skills/corral"), home), vec![PathBuf::from("/opt/claude/skills")]);
    }

    /// A program still open for writing elsewhere ("Text file busy") starts once that ends,
    /// instead of failing: here a copy of it stays open for 100 ms.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_program_busy_for_a_moment_still_runs() {
        let dir = std::env::temp_dir().join(format!("corral-test-busy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let program = dir.join("busy");
        std::fs::write(&program, "#!/bin/sh\necho 2.0.1\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let held = std::fs::OpenOptions::new().write(true).open(&program).unwrap();
        let busy = Command::new(&program).arg("--version").output();
        assert_eq!(busy.err().map(|e| e.kind()), Some(std::io::ErrorKind::ExecutableFileBusy), "the program wasn't busy");
        let release = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(100));
            drop(held);
        });
        assert_eq!(version_of(&program, "--version"), "2.0.1");
        release.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A rig in user mode installs R in your home folder, so it needs no sudo; any other
    /// answer (admin, nothing set, a rig without the command) is admin mode.
    #[test]
    fn a_user_mode_rig_needs_no_sudo() {
        let dir = std::env::temp_dir().join(format!("corral-test-rig-mode-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (answer, user) in [("user", true), ("admin", false), ("", false)] {
            let rig = dir.join(format!("rig-{}", if answer.is_empty() { "unset" } else { answer }));
            std::fs::write(&rig, format!("#!/bin/sh\necho {answer}\n")).unwrap();
            std::fs::set_permissions(&rig, std::fs::Permissions::from_mode(0o755)).unwrap();
            assert_eq!(rig_user_mode(&rig), user, "{answer}");
        }
        let failing = dir.join("rig-old");
        std::fs::write(&failing, "#!/bin/sh\nexit 2\n").unwrap();
        std::fs::set_permissions(&failing, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(!rig_user_mode(&failing));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// uv goes in after uvx: when uvx can't, uv keeps its old version, which is what makes
    /// the next install bring both again.
    #[test]
    fn a_uvx_that_cant_go_in_leaves_the_old_uv() {
        let dir = std::env::temp_dir().join(format!("corral-uv-pair-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("uvx/in-the-way")).unwrap(); // a folder where uvx goes
        std::fs::write(dir.join("uv"), "old uv").unwrap();
        let programs: Vec<(&str, Vec<u8>)> = UV_PROGRAMS.iter().map(|n| (*n, format!("new {n}").into_bytes())).collect();
        assert!(place_all(&dir, &programs).unwrap_err().starts_with("uvx: "));
        assert_eq!(std::fs::read_to_string(dir.join("uv")).unwrap(), "old uv");
        assert!(!dir.join(".uvx.part").exists(), "no half-written uvx left behind");
        std::fs::remove_dir_all(dir.join("uvx")).unwrap();
        place_all(&dir, &programs).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("uv")).unwrap(), "new uv");
        assert_eq!(std::fs::read_to_string(dir.join("uvx")).unwrap(), "new uvx");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// uv's own installer's copy (its receipt names the folder) updates itself; a plain uv
    /// in Corral's bin that matches Corral's mark is the one Corral brought; a plain one
    /// without it was placed by hand; anything else is yours.
    #[test]
    fn corral_tells_where_a_uv_came_from() {
        let home = std::env::temp_dir().join(format!("corral-uv-from-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let (bin, other) = (home.join(".local/bin"), home.join("elsewhere"));
        for d in [&bin, &other, &home.join(".config/uv")] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(bin.join("uv"), "").unwrap();
        std::fs::write(other.join("uv"), "").unwrap();
        let (receipt, mark) = (home.join(".config/uv/uv-receipt.json"), home.join("uv-placed"));
        let from = |uv: &Path| uv_from_at(uv, &bin, &receipt, &home, &mark);
        // A plain uv with no receipt and no mark: put there by hand (or by an older Corral).
        assert_eq!(from(&bin.join("uv")), UvFrom::Placed);
        mark_uv(&bin.join("uv"), &mark);
        assert_eq!(from(&bin.join("uv")), UvFrom::Corral);
        // Replaced by hand after Corral placed it: the mark no longer matches.
        std::fs::write(bin.join("uv"), "another uv").unwrap();
        assert_eq!(from(&bin.join("uv")), UvFrom::Placed);
        assert_eq!(from(&other.join("uv")), UvFrom::Other);
        std::fs::write(&receipt, format!(r#"{{"binaries":["uv","uvx"],"install_prefix":"{}","version":"0.10.4"}}"#, bin.display())).unwrap();
        assert_eq!(from(&bin.join("uv")), UvFrom::Installer);
        std::fs::remove_file(&receipt).unwrap();
        let pip = home.join(".local/lib/python3.12/site-packages/uv-0.10.4.dist-info");
        std::fs::create_dir_all(&pip).unwrap();
        assert_eq!(from(&bin.join("uv")), UvFrom::Other);
        let _ = std::fs::remove_dir_all(&home);
    }

    /// Corral's own copy of a program is the one in its tools folder, linked from its bin;
    /// a program of yours, wherever it is, isn't, so Corral leaves it alone.
    #[test]
    fn a_link_to_a_copy_that_doesnt_answer_goes() {
        let dir = std::env::temp_dir().join(format!("corral-test-broken-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let program = |name: &str, body: &str| {
            let p = dir.join(name);
            std::fs::write(&p, body).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            p
        };
        let (good, broken) = (program("good", "#!/bin/sh\necho 1.5.6\n"), program("broken", ""));
        for (target, kept) in [(good, true), (broken, false), (dir.join("gone"), false)] {
            let link = dir.join("link");
            let _ = std::fs::remove_file(&link);
            symlink(&target, &link).unwrap();
            drop_broken_link(&link);
            assert_eq!(std::fs::symlink_metadata(&link).is_ok(), kept, "{}", target.display());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn corral_knows_the_version_of_its_own_copy() {
        let root = std::env::temp_dir().join(format!("corral-test-owntools-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (bin, tools, mine) = (root.join("bin"), root.join("tools"), root.join("mine"));
        for d in [&bin, &tools.join("fresh-0.5.8"), &mine] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(tools.join("fresh-0.5.8/fresh"), "").unwrap();
        // tools/bin/fresh, what Corral runs, leads to the version folder.
        std::fs::create_dir_all(tools.join("bin")).unwrap();
        symlink(tools.join("fresh-0.5.8/fresh"), tools.join("bin/fresh")).unwrap();
        assert_eq!(copy_version(&tools.join("bin/fresh"), "fresh").as_deref(), Some("0.5.8"));
        // ~/.local/bin/fresh linked to it says the same.
        symlink(tools.join("bin/fresh"), bin.join("fresh")).unwrap();
        assert_eq!(copy_version(&bin.join("fresh"), "fresh").as_deref(), Some("0.5.8"));
        // Not there, or a program of yours: no version of Corral's.
        assert_eq!(copy_version(&tools.join("bin/air"), "air"), None);
        std::fs::write(mine.join("air"), "").unwrap();
        assert_eq!(copy_version(&mine.join("air"), "air"), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Only Ark versions the console would never start go: not the newest (the one it
    /// runs), not the one ark_bin names, not the one this Corral was tested with.
    #[test]
    fn unused_ark_versions_are_the_only_ones_removed() {
        let dir = std::env::temp_dir().join(format!("corral-test-arks-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for v in ["0.1.240", "0.1.250", ARK_VERSION, "0.1.260", "empty"] {
            std::fs::create_dir_all(dir.join(v)).unwrap();
            if v != "empty" {
                std::fs::write(dir.join(v).join("ark"), "").unwrap();
            }
        }
        let newest = dir.join("0.1.260/ark");
        let chosen = dir.join("0.1.240/ark");
        // A link to a folder of yours with an Ark in it: neither is touched.
        let yours = std::env::temp_dir().join(format!("corral-test-arks-yours-{}", std::process::id()));
        std::fs::create_dir_all(&yours).unwrap();
        std::fs::write(yours.join("ark"), "").unwrap();
        symlink(&yours, dir.join("0.1.230")).unwrap();
        let gone: Vec<String> = unused_arks(&dir, &[newest.clone(), chosen.clone()]).iter().map(|d| d.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(gone, ["0.1.250"]);
        // ark_bin through a link elsewhere (~/.local/bin/ark) keeps the version it points to.
        let linked = yours.join("bin-ark");
        symlink(dir.join("0.1.250/ark"), &linked).unwrap();
        assert!(unused_arks(&dir, &[newest, chosen, linked]).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&yours);
    }

    /// The system a ping names when it isn't WSL.
    const SYS: &str = if cfg!(target_os = "macos") { "macos" } else { "linux" };

    /// Without pak, httpgd's system libraries come from Corral's own list, by -dev names that
    /// every Ubuntu and Debian release has; nothing for other packages, or on macOS.
    #[test]
    fn httpgd_system_libraries_without_pak() {
        let got = known_system_libs(&["httpgd"]);
        if cfg!(target_os = "macos") {
            assert_eq!(got, None);
        } else if which("apt-get").is_some() {
            assert_eq!(got.as_deref(), Some("sudo apt install libcairo2-dev libtiff-dev"));
        }
        assert_eq!(known_system_libs(&["nanoparquet"]), None);
    }

    /// duckdb on macOS goes in only compiled, never from source.
    #[test]
    fn duckdb_on_macos_goes_in_only_compiled() {
        let code = r_install_binary_code(&["duckdb", "DBI"]);
        assert!(code.contains(r#"install.packages(pkgs, lib = lib, quiet = TRUE, type = "binary")"#), "{code}");
        assert!(code.contains(r#"pkgs <- c("duckdb", "DBI")"#) && !code.contains("pak::"), "{code}");
    }

    /// httpgd and unigd on macOS come compiled from CRAN, but only in the versions the
    /// snapshot (or your repository) has; what they need comes from the snapshot.
    #[test]
    fn httpgd_on_macos_comes_from_cran_only_in_the_snapshots_version() {
        let code = httpgd_from_cran_code();
        assert!(code.contains(r#"want <- c("unigd", "httpgd")"#), "{code}");
        assert!(code.contains(&format!(r#"cran <- c(CRAN = "{CRAN}")"#)), "{code}");
        assert!(code.contains(r#"identical(unname(snap[want, "Version"]), unname(bin[want, "Version"]))"#), "{code}");
        assert!(code.contains("tools::package_dependencies(want, db = snap"), "{code}");
        assert!(code.contains(r#"install.packages(want, lib = lib, repos = cran, type = "binary", dependencies = FALSE"#), "{code}");
        assert!(code.contains(r#"CRAN = paste0("https://p3m.dev/cran/", day)"#), "the snapshot decides the version: {code}");
        assert!(code.starts_with(R_LIB));
        // When the versions differ, it says which, from where and which way.
        assert!(code.contains(&format!(r#"cat("{CRAN_DIFFERS}", if (posit) "snapshot" else "yours","#)), "{code}");
        assert!(code.contains(r#"package_version(v(bin)) > package_version(v(snap))"#), "{code}");
    }

    /// Only the log's last run counts: an earlier run's lines are another day's.
    #[test]
    fn the_marks_come_from_the_logs_last_run_only() {
        let log = "\n==> 20261209 old\ncorral-cran-differs: snapshot ahead httpgd 2.1.3 2.1.4 \n\
                   \n==> 20261212 install.packages(want)\nsomething else\ncorral-cran-differs: snapshot ahead unigd 0.2.0 1.0.0 \n";
        assert_eq!(marked(log, CRAN_DIFFERS), vec!["snapshot ahead unigd 0.2.0 1.0.0".to_string()]);
        assert!(marked("\n==> 20261212 x\nall fine\n", CRAN_DIFFERS).is_empty());
        assert_eq!(marked("corral-cran-differs: yours behind unigd 1.0.0 0.2.0", CRAN_DIFFERS).len(), 1, "a log without a header");
        // A log this run couldn't open (yours to read, not to write) gives nothing of
        // earlier runs; one it added to gives what it added, from where it started.
        let old = "\n==> 20261209 old\ncorral-cran-differs: snapshot ahead unigd 0.2.0 1.0.0 \n";
        assert!(marked(&this_run(old.as_bytes(), None), CRAN_DIFFERS).is_empty());
        let grown = format!("{old}\n==> 20261212 new\nall fine\n");
        assert!(marked(&this_run(grown.as_bytes(), Some(old.len() as u64)), CRAN_DIFFERS).is_empty());
        // A log run_r replaced starts at 0 in the new file, however long the old one was:
        // a new run as long as the old log or longer keeps all its lines.
        let new = format!("\n==> 20261212 new\n{}corral-cran-differs: snapshot ahead unigd 0.2.0 1.0.0 \n", "x\n".repeat(old.len()));
        assert!(new.len() >= old.len());
        assert_eq!(marked(&this_run(new.as_bytes(), Some(0)), CRAN_DIFFERS).len(), 1);
        assert!(this_run(b"short", Some(10)).is_empty(), "a start past the end");
    }

    /// Where run_r's output starts in the log: the length of the file it opened, 0 when
    /// it put a new one in place of one readable by others; None when it couldn't open it.
    #[test]
    fn run_r_starts_this_runs_output_where_the_file_it_opened_ends() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("corral-test-run-r-from-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let log = dir.join("install-r.log");
        std::fs::write(&log, "a long earlier run\n".repeat(50)).unwrap();
        std::fs::set_permissions(&log, std::fs::Permissions::from_mode(0o644)).unwrap();
        let f = open_private_log(&log).unwrap();
        assert_eq!(f.metadata().unwrap().len(), 0, "readable by others: a new file");
        drop(f);
        std::fs::write(&log, "kept\n").unwrap();
        let f = open_private_log(&log).unwrap();
        assert_eq!(f.metadata().unwrap().len(), 5, "private: appended to");
        drop(f);
        std::fs::set_permissions(&log, std::fs::Permissions::from_mode(0o400)).unwrap();
        if std::fs::OpenOptions::new().append(true).open(&log).is_err() {
            assert!(open_private_log(&log).is_none(), "readable, not writable: no output there");
        }
        std::fs::set_permissions(&log, std::fs::Permissions::from_mode(0o600)).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// httpgd's step on a Mac when CRAN's compiled build and the snapshot differ: the
    /// versions, and the command that takes CRAN's now only when CRAN's is the newer one.
    #[test]
    fn a_mac_waiting_for_the_snapshot_is_told_why_and_until_when() {
        let lines = |v: &[&str]| v.iter().map(|l| l.to_string()).collect::<Vec<_>>();
        let ahead = cran_differs_step(&lines(&["snapshot ahead unigd 0.2.0 1.0.0"])).unwrap();
        assert!(ahead.contains("(unigd 1.0.0, ") && ahead.contains(" unigd 0.2.0)"), "{ahead}");
        assert!(ahead.contains(tr("three days", "tres días")) && ahead.contains("corral install"), "{ahead}");
        assert!(ahead.ends_with(&format!(r#"Rscript -e 'install.packages(c("unigd", "httpgd"), repos = "{CRAN}", type = "binary")'"#)), "{ahead}");
        let two = cran_differs_step(&lines(&["snapshot ahead unigd 0.2.0 1.0.0", "snapshot ahead httpgd 2.1.4 2.1.5"])).unwrap();
        assert!(two.contains(&format!("unigd 1.0.0{}httpgd 2.1.5", tr(" and ", " y "))), "{two}");
        let none = cran_differs_step(&lines(&["snapshot ahead httpgd - 2.1.5"])).unwrap();
        assert!(none.contains(&format!("httpgd {}", tr("none", "ninguna"))), "{none}");
        // CRAN behind, or your own repositories: nothing to take now from CRAN.
        for l in ["snapshot behind unigd 1.0.0 0.2.0", "yours ahead unigd 0.2.0 1.0.0"] {
            let text = cran_differs_step(&lines(&[l])).unwrap();
            assert!(!text.contains("Rscript") && text.contains("corral install"), "{text}");
        }
        assert!(cran_differs_step(&lines(&["yours ahead unigd 0.2.0 1.0.0"])).unwrap().contains(tr("your R repositories", "tus repositorios de R")));
        // Nothing, or a line it can't read: the usual step.
        assert_eq!(cran_differs_step(&[]), None);
        assert_eq!(cran_differs_step(&lines(&["snapshot ahead unigd"])), None);
    }

    /// A month without a look for a newer version, and Corral says how long it has been;
    /// before that, or with no date at all, nothing.
    #[test]
    fn a_month_without_a_look_is_said() {
        let day = 86_400;
        let now = 1_800_000_000;
        assert_eq!(reminder_days(Some(now - 29 * day), now), None);
        assert_eq!(reminder_days(Some(now - 30 * day), now), Some(30));
        assert_eq!(reminder_days(Some(now - 45 * day - 10), now), Some(45));
        assert_eq!(reminder_days(None, now), None);
        // A clock behind the last look counts as a look just made.
        assert_eq!(reminder_days(Some(now + day), now), None);
    }

    #[test]
    fn a_newer_version_is_shown_until_it_is_installed() {
        assert_eq!(newer_than_installed(Some("0.1.24"), Some("0.1.23"), "0.1.23").as_deref(), Some("0.1.24"));
        // Installed by `corral update` while this (old) pane runs: no longer news.
        assert_eq!(newer_than_installed(Some("0.1.24"), Some("0.1.24"), "0.1.23"), None);
        // A build ahead of what was installed, or of what is published.
        assert_eq!(newer_than_installed(Some("0.1.24"), Some("0.1.23"), "0.1.25"), None);
        assert_eq!(newer_than_installed(Some("0.1.24"), None, "0.1.23").as_deref(), Some("0.1.24"));
        assert_eq!(newer_than_installed(Some("0.1.10"), Some("0.1.9"), "0.1.9").as_deref(), Some("0.1.10"));
        // A new minor version is newer than any patch of the one before.
        assert_eq!(newer_than_installed(Some("0.2.0"), Some("0.1.29"), "0.1.29").as_deref(), Some("0.2.0"));
        assert_eq!(newer_than_installed(Some("0.1.30"), Some("0.2.0"), "0.2.0"), None);
        assert_eq!(newer_than_installed(None, Some("0.1.23"), "0.1.23"), None);
    }

    #[test]
    fn the_ping_says_which_version_an_update_replaced() {
        let none: [(&str, String); 0] = [];
        assert_eq!(ping_body(None, true, false, &none, &[]),
                   format!(r#"{{"version":"{VERSION}","system":"wsl","kind":"new","source":"release"}}"#));
        assert_eq!(ping_body(Some("0.1.15"), false, true, &none, &[]),
                   format!(r#"{{"version":"{VERSION}","system":"{SYS}","kind":"update","source":"clone","from":"0.1.15"}}"#));
        // A version that doesn't read as one is left out, and it is still an update.
        let odd = ping_body(Some(r#"0.1"}x"#), true, false, &none, &[]);
        assert!(odd.contains(r#""kind":"update""#) && !odd.contains("from"), "{odd}");
        assert!(!ping_body(Some(""), true, false, &none, &[]).contains("from"));
    }

    #[test]
    fn the_ping_carries_where_corral_runs_in_categories() {
        let envs = [("agent", "claude".to_string()), ("distro", "noble".to_string()), ("herdr", "0.9.5".to_string()),
                    ("r", "4.6".to_string()), ("python", "uv".to_string())];
        assert_eq!(ping_body(None, true, false, &envs, &[]),
                   format!(r#"{{"version":"{VERSION}","system":"wsl","kind":"new","source":"release","agent":"claude","distro":"noble","herdr":"0.9.5","r":"4.6","python":"uv"}}"#));
        // The R packages that didn't go in.
        assert!(ping_body(None, true, false, &envs, &["httpgd", "duckdb"]).contains(r#""r_failed":["httpgd","duckdb"]"#),
                "{}", ping_body(None, true, false, &envs, &["httpgd", "duckdb"]));
        assert!(!ping_body(None, true, false, &envs, &[]).contains("r_failed"));
        assert_eq!(uninstall_body(false, false), format!(r#"{{"version":"{VERSION}","system":"{SYS}","kind":"uninstall","source":"release"}}"#));
        let installed = |c: &str| c == "codex";
        assert_eq!(agent_kind(None, installed), "codex");
        assert_eq!(agent_kind(None, |_: &str| false), "none");
        assert_eq!(agent_kind(Some("none"), installed), "none");
        assert_eq!(agent_kind(Some("/usr/local/bin/claude --model x"), installed), "claude");
        assert_eq!(agent_kind(Some("my-own-agent --flag"), installed), "other");
        assert_eq!(major_minor("4.6.1"), "4.6");
        assert_eq!(major_minor("R version"), "unknown");
        assert!(plain_version("0.9.5") && plain_version("1.4") && !plain_version("0.9.5-beta") && !plain_version("1.2.3.4"));
    }

    #[test]
    fn only_corral_s_own_links_under_the_old_skill_name_go() {
        let base = std::env::temp_dir().join(format!("corral-skill-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (a, b, c) = (base.join("agents"), base.join("claude"), base.join("gemini"));
        for d in [&a, &b, &c] {
            std::fs::create_dir_all(d).unwrap();
        }
        symlink("/somewhere/corral-term/skills/corral-r", a.join(OLD_SKILL)).unwrap(); // Corral's: goes
        std::fs::create_dir_all(b.join(OLD_SKILL)).unwrap(); // a folder of yours: stays
        symlink("/elsewhere/my-skill", c.join(OLD_SKILL)).unwrap(); // a link of yours: stays
        assert_eq!(old_skill_links_in(&[a.clone(), b, c]), vec![a.join(OLD_SKILL)]);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn new_versions_are_checked_once_a_day_and_told_once() {
        assert!(check_due(None, 1_000_000));
        assert!(!check_due(Some(1_000_000.0), 1_000_000 + 3600));
        assert!(check_due(Some(1_000_000.0), 1_000_000 + CHECK_EVERY));
        assert!(check_due(Some(2_000_000.0), 1_000_000)); // the clock went back
        assert!(worth_telling("0.1.17", "0.1.18", None));
        assert!(!worth_telling("0.1.17", "0.1.18", Some("0.1.18")));
        assert!(worth_telling("0.1.17", "0.1.19", Some("0.1.18")));
        assert!(!worth_telling("0.1.17", "0.1.17", None));
        assert!(!worth_telling("0.1.18", "0.1.17", None)); // a build ahead of the latest
        assert!(worth_telling("0.1.9", "0.1.10", None)); // not compared as text
    }

    #[test]
    fn the_stop_ping_says_what_was_missing() {
        let none: [(&str, String); 0] = [];
        assert_eq!(stop_body(&["herdr", "r_packages"], true, false, &none),
                   format!(r#"{{"version":"{VERSION}","system":"wsl","kind":"stopped","source":"release","missing":["herdr","r_packages"]}}"#));
    }

    #[test]
    fn update_reads_the_latest_tag() {
        assert_eq!(tag_of("https://github.com/paulovillarroel/corral-term/releases/tag/v0.1.12\n").as_deref(), Some("v0.1.12"));
        // A notice's body: whole when it fits, else cut between words.
        assert_eq!(shortened("Plots in color.", 240), "Plots in color.");
        assert_eq!(shortened("Plots in color; a faster console and more", 30), "Plots in color; a faster…");
        assert_eq!(shortened(&"a".repeat(50), 20), format!("{}…", "a".repeat(19)));
        assert_eq!(tag_of("https://github.com/paulovillarroel/corral-term/releases"), None);
        assert_eq!(tag_of("https://github.com/x/releases/tag/nightly"), None);
        assert_eq!(tag_of(""), None);
    }

    #[test]
    fn update_knows_what_to_do() {
        assert_eq!(next_step("0.1.12", "0.1.12", false), Next::UpToDate);
        assert_eq!(next_step("0.1.11", "0.1.12", false), Next::Install);
        assert_eq!(next_step("0.1.9", "0.1.12", false), Next::Install); // not compared as text
        assert_eq!(next_step("0.1.11", "0.1.12", true), Next::FromClone);
        assert_eq!(next_step("0.2.0", "0.1.12", false), Next::Ahead);
    }

    #[test]
    fn keys_block_old_and_new_markers() {
        let block = |begin: &str| format!("[keys]\nprefix = \"ctrl+b\"\n\n{begin}\n[[keys.command]]\nkey = \"prefix+t\"\n{KEYS_END}\n\n# mine\n");
        for begin in [KEYS_BEGIN, KEYS_BEGIN_OLD] {
            let text = block(begin);
            assert_eq!(keys_block_start(&text), text.find(begin));
            assert_eq!(without_keys_block(&text), "[keys]\nprefix = \"ctrl+b\"\n# mine\n");
        }
        let both = format!("{}{}", block(KEYS_BEGIN_OLD), block(KEYS_BEGIN));
        assert!(!without_keys_block(&both).contains("prefix+t"));
        assert_eq!(without_keys_block("a = 1\n"), "a = 1\n");
    }

    #[test]
    fn every_download_has_a_sha256() {
        let hex = |h: &str| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase());
        for (name, _, _, _, files) in DOWNLOADS {
            for (url, sha) in files {
                assert!(hex(sha), "{name}: {url}");
            }
        }
    }

    #[test]
    fn renamed_actions() {
        let text = "command = \"corral.atajos\"\ncommand = \"corral.layout-codigo\"\ncommand = \"corral.layout\"\n";
        assert_eq!(with_renamed_actions(text), "command = \"corral.keys\"\ncommand = \"corral.layout-code\"\ncommand = \"corral.layout\"\n");
        // A setting's options went to the settings window, the old theme names too.
        let text = "command = \"corral.tema-herdr\"\ncommand = \"corral.agents-ask\"\ncommand = \"corral.audit\"\n";
        assert_eq!(with_renamed_actions(text), "command = \"corral.settings\"\ncommand = \"corral.settings\"\ncommand = \"corral.audit\"\n");
        // TOML's single quotes too.
        let text = "command = 'corral.agents-ask'\ncommand = 'corral.atajos'\ncommand = 'corral.audit-30x'\n";
        assert_eq!(with_renamed_actions(text), "command = 'corral.settings'\ncommand = 'corral.keys'\ncommand = 'corral.audit-30x'\n");
    }

    #[test]
    fn the_herdr_it_brings_is_one_corral_accepts() {
        let (v, files) = HERDR;
        assert!(as_tuple(v) >= HERDR_MIN, "{v}");
        for (url, sha) in files {
            assert!(url.starts_with("https://github.com/herdrdev/herdr/releases/download/") && url.contains("{v}"), "{url}");
            assert!(sha.len() == 64 && sha.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()), "{sha}");
        }
    }

    #[test]
    fn r_packages_go_in_with_pak_when_your_r_has_it() {
        assert_eq!(install_r_with(&["httpgd", "jsonlite"], true, &HintRepos::Cran), r#"Rscript -e 'pak::pak(c("httpgd", "jsonlite"))'"#);
        assert_eq!(install_r_with(&["rlang"], false, &HintRepos::Cran), format!(r#"Rscript -e 'install.packages(c("rlang"), repos = "{CRAN}")'"#));
        let pak = r_install_code_with(&["httpgd"], true, false);
        assert!(pak.contains("pak::pak(pkgs, lib = lib, upgrade = FALSE, ask = FALSE)") && pak.contains("pkg.sysreqs = FALSE"), "{pak}");
        // With sudo allowed (your password, or none needed), pak installs the system libraries.
        assert!(r_install_code_with(&["httpgd"], true, true).contains("pkg.sysreqs = TRUE"));
        // An R without pak gets it from pak's own repository, built for its system.
        assert!(pak_install_code().contains(r#"sprintf("https://r-lib.github.io/p/pak/stable/%s/%s/%s", .Platform$pkgType, R.Version()$os, R.Version()$arch)"#));
        let base = r_install_code(&["httpgd"], false);
        assert!(base.contains("install.packages(pkgs, lib = lib, quiet = TRUE)") && !base.contains("pak"), "{base}");
    }

    /// The command to install a package yourself takes it from where the installer does:
    /// your repositories or R's own, not CRAN, which an institution's network may block.
    #[test]
    fn the_command_to_install_an_r_package_uses_your_repositories() {
        assert_eq!(hint_repos("", false), HintRepos::Cran);
        assert_eq!(hint_repos(" , ", false), HintRepos::Cran);
        // R's own mirror, read as the probe and the installer read it: without your
        // .Rprofile, which could send it to CRAN; without pak, minus "@CRAN@", which stops
        // install.packages without a terminal (r_repos_code leaves it out too).
        assert_eq!(hint_repos("", true), HintRepos::Rs);
        assert_eq!(install_r_with(&["duckdb", "DBI"], false, &HintRepos::Rs),
                   r#"Rscript --no-init-file -e 'install.packages(c("duckdb", "DBI"), repos = setdiff(getOption("repos"), "@CRAN@"))'"#);
        assert_eq!(install_r_with(&["duckdb"], true, &HintRepos::Rs), r#"Rscript --no-init-file -e 'pak::pak(c("duckdb"))'"#);
        // CORRAL_R_REPOS goes first, as in r_repos_code, for pak too; read from the variable
        // as r_repos_code reads it, never written out: a URL can carry a token, in its
        // password, its query or its path, and the checklist's output gets shared.
        let named = hint_repos("https://a.example.org/cran, https://b.example.org/cran\n", true);
        assert_eq!(named, HintRepos::Named);
        assert_eq!(install_r_with(&["duckdb"], false, &named),
                   r#"Rscript -e 'install.packages(c("duckdb"), repos = strsplit(trimws(Sys.getenv("CORRAL_R_REPOS")), "[[:space:],]+")[[1]])'"#);
        assert_eq!(install_r_with(&["duckdb"], true, &named),
                   r#"Rscript -e 'options(repos = strsplit(trimws(Sys.getenv("CORRAL_R_REPOS")), "[[:space:],]+")[[1]]); pak::pak(c("duckdb"))'"#);
        assert!(r_repos_code(None).contains(r#"set <- trimws(Sys.getenv("CORRAL_R_REPOS"))"#) && r_repos_code(None).contains(r#"strsplit(set, "[[:space:],]+")[[1]]"#));
        for secret in ["https://me:secret@mirror.example.org/cran", "https://mirror.example.org/cran?token=secret", "https://dl.example.org/secret/org/cran/"] {
            assert_eq!(hint_repos(secret, false), HintRepos::Named);
            assert!(!install_r_with(&["duckdb"], false, &hint_repos(secret, false)).contains("secret"), "{secret}");
        }
    }

    /// The install log is readable only by you, also one an earlier version left open.
    #[test]
    fn the_install_log_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("corral-log-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("install-r.log");
        std::fs::write(&log, "old\n").unwrap();
        std::fs::set_permissions(&log, std::fs::Permissions::from_mode(0o644)).unwrap();
        let open_before = std::fs::File::open(&log).unwrap();
        use std::io::Write;
        let mut f = open_private_log(&log).unwrap();
        writeln!(f, "new").unwrap();
        assert_eq!(std::fs::metadata(&log).unwrap().permissions().mode() & 0o777, 0o600);
        // A new file: what is added doesn't reach one opened while the old was readable.
        let mut seen = String::new();
        std::io::Read::read_to_string(&mut &open_before, &mut seen).unwrap();
        assert_eq!(seen, "old\n");
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "new\n");
        // A private one is kept and added to.
        assert!(open_private_log(&log).is_some());
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "new\n");
        let fresh = dir.join("new.log");
        assert!(open_private_log(&fresh).is_some());
        assert_eq!(std::fs::metadata(&fresh).unwrap().permissions().mode() & 0o777, 0o600);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn r_packages_come_from_your_repos_or_a_snapshot_at_least_three_days_old() {
        let code = r_repos_code(Some("noble"));
        assert!(code.contains(r#"Sys.getenv("CORRAL_R_REPOS")"#) && code.contains("length(own) && !all(public)"), "{code}");
        assert!(code.contains("day <- format(Sys.Date() - 3)"), "{code}");
        assert!(code.contains(r#"P3M = paste0("https://p3m.dev/cran/__linux__/noble/", day)"#), "{code}");
        assert!(code.contains(r#"CRAN = paste0("https://p3m.dev/cran/", day)"#), "{code}");
        // No live repository next to the snapshot: the newest version would win.
        assert!(!code.contains("/latest") && !code.contains(r#"= "https://cloud.r-project.org""#), "{code}");
        // rig sets packagemanager.posit.co (.co, not .com): it is Posit's, not an institution's;
        // and on macOS cran-archive.r-project.org: every r-project.org host is CRAN's.
        assert!(code.contains(r#""packagemanager.posit.co", "packagemanager.rstudio.com")"#), "{code}");
        assert!(code.contains(r#"host == "r-project.org" | endsWith(host, ".r-project.org")"#), "{code}");
        // Plain string functions, the same on every R: no character classes in the host's regex.
        assert!(code.lines().filter(|l| l.starts_with("host <-")).all(|l| !l.contains("[[:")), "{code}");
        // The log names the repositories, without a password a URL may carry.
        assert!(code.contains(r#"sub("://[^/@]*@", "://***@", unname(repos), perl = TRUE)"#), "{code}");
        assert!(!r_repos_code(None).contains("__linux__"));
        assert!(r_install_code(&["jsonlite"], false).contains("options(repos = repos)"));
    }

    /// Posit's compiled packages: a release's own build where Posit still makes one, its
    /// build for any Linux with glibc 2.28 or newer elsewhere, none without glibc.
    #[test]
    fn r_packages_come_compiled_on_any_linux_with_glibc() {
        for c in ["jammy", "noble", "resolute", "trixie"] {
            assert_eq!(p3m_platform_for(Some(c), Some((2, 35))).as_deref(), Some(c));
            assert_eq!(p3m_platform_for(Some(c), None).as_deref(), Some(c), "getconf isn't needed for a release Posit builds for");
        }
        // Posit no longer builds for Ubuntu 20.04 or Debian 11 and 12; Fedora and Arch have no codename.
        for c in [Some("focal"), Some("bullseye"), Some("bookworm"), Some("questing"), None] {
            assert_eq!(p3m_platform_for(c, Some((2, 31))).as_deref(), Some(MANYLINUX), "{c:?}");
        }
        assert_eq!(p3m_platform_for(None, Some((2, 28))).as_deref(), Some(MANYLINUX));
        assert_eq!(p3m_platform_for(None, Some((2, 17))), None, "CentOS 7's glibc is too old");
        assert_eq!(p3m_platform_for(None, None), None, "Alpine has no glibc");
        assert_eq!(glibc_from("glibc 2.39\n"), Some((2, 39)));
        assert_eq!(glibc_from("glibc 2.28.9000"), Some((2, 28)));
        assert_eq!(glibc_from(""), None);
        assert_eq!(glibc_from("musl libc 1.2.5"), None);
        // With repositories you named, Corral can't tell whether duckdb comes compiled.
        assert!(linux_binaries(true, None, false) && linux_binaries(true, Some("  "), false));
        assert!(!linux_binaries(true, Some("https://cloud.r-project.org"), false) && !linux_binaries(false, None, false));
        assert!(r_repos_code(Some(MANYLINUX)).contains(r#"P3M = paste0("https://p3m.dev/cran/__linux__/manylinux_2_28/", day)"#));
    }

    /// Nor with repositories R keeps of its own, an institution's mirror in R's
    /// Rprofile.site, which the installer installs from: r_probe reads them in the call
    /// that looks for R's packages, by the same test r_repos_code keeps them by.
    #[test]
    fn r_packages_from_an_institutions_mirror_may_not_come_compiled() {
        assert!(!linux_binaries(true, None, true) && !linux_binaries(true, Some(""), true));
        assert!(!linux_binaries(true, Some("https://mirror.example.org/cran"), true));
        // One test, the same text in both: the probe's answer is the choice r_repos_code makes.
        let repos = r_repos_code(Some("noble"));
        assert!(repos.starts_with(R_OWN_REPOS) && repos.contains("} else if (keep_own) {\n  own\n}"), "{repos}");
        assert!(R_OWN_REPOS.starts_with(r#"own <- getOption("repos")"#), "{R_OWN_REPOS}");
        assert!(R_OWN_REPOS.ends_with("keep_own <- length(own) && !all(public)"), "{R_OWN_REPOS}");
    }

    /// A package from a release's own build that doesn't load goes in again, with what it
    /// needs that doesn't load either, from the build for any Linux, from Posit only.
    #[test]
    fn a_package_that_doesnt_load_goes_in_again_from_the_build_for_any_linux() {
        let code = r_portable_code(&["httpgd"]);
        assert!(code.starts_with(R_LIB));
        assert!(code.contains(r#"P3M = paste0("https://p3m.dev/cran/__linux__/manylinux_2_28/", day)"#), "{code}");
        // Only with Posit's snapshot, as r_repos_code chose it: not with repositories of
        // yours, even when one of them is named P3M (rig names its own so) or sits next to it.
        assert!(code.contains("if (!posit) quit(status = 1)"), "not with your own repositories: {code}");
        let repos = r_repos_code(Some(MANYLINUX));
        assert!(repos.contains("posit <- FALSE") && repos.contains("  posit <- TRUE\n  c(P3M = "), "{repos}");
        assert!(code.contains(r#"tools::package_dependencies(pkgs, db = db, which = c("Depends", "Imports"), recursive = TRUE)"#), "{code}");
        assert!(code.contains("broken <- need[!vapply(need, loads, logical(1))]"), "{code}");
        assert!(code.contains("install.packages(broken, lib = lib, quiet = TRUE)") && !code.contains("pak::"), "{code}");
        // Whether they load is asked of a new R process (r_install_portable), not this one.
        assert!(code.ends_with("# net: r-packages"), "{code}");
    }

    #[test]
    fn pak_s_system_commands_come_with_sudo_and_nothing_else() {
        let text = "✔ Updated metadata database\napt-get -y update\napt-get -y install libcairo2-dev libpng-dev\n\n";
        assert_eq!(with_sudo(text).as_deref(), Some("sudo apt-get -y update && sudo apt-get -y install libcairo2-dev libpng-dev"));
        assert_eq!(with_sudo("sudo dnf install -y cairo-devel\n").as_deref(), Some("sudo dnf install -y cairo-devel"));
        assert_eq!(with_sudo("ℹ nothing to install\n"), None);
    }

    #[test]
    fn the_uv_it_brings_is_pinned_and_checked() {
        let (v, files) = UV;
        assert!(plain_version(v), "{v}");
        for ((url, sha), ending) in files.iter().zip(["x86_64-unknown-linux-musl.tar.gz", "aarch64-apple-darwin.tar.gz", "x86_64-apple-darwin.tar.gz"]) {
            assert!(url.starts_with("https://github.com/astral-sh/uv/releases/download/{v}/") && url.ends_with(ending), "{url}");
            assert!(sha.len() == 64 && sha.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()), "{sha}");
        }
    }

    #[test]
    fn enter_says_yes_to_bringing_what_is_missing() {
        for answer in ["", "\n", "y", "Yes\n", "s", "sí\n", " SI "] {
            assert!(said_yes(answer), "{answer:?}");
        }
        for answer in ["n", "no\n", "N", "q"] {
            assert!(!said_yes(answer), "{answer:?}");
        }
    }

    #[test]
    fn what_it_can_bring_still_counts_as_missing() {
        let herdr = || check("required", State::Missing, "herdr", "", &["Install herdr:", "  curl …"]).id("herdr").brings("herdr", "herdr 0.9.5");
        let fine = || check("required", State::Ok, "System", "", &[]);
        assert!(!missing_steps(&[herdr(), fine()], "again", true, true));
        assert!(!missing_steps(&[herdr(), fine()], "again", false, false));
        assert!(missing_steps(&[fine()], "again", true, true));
        assert_eq!(and_list(&["herdr"]), "herdr");
        assert!(and_list(&["a", "b", "c"]).starts_with("a, b"));
    }

    /// Weeks start on Monday, in UTC days since 1970-01-01, as api/installed.js counts them.
    #[test]
    fn weeks_start_on_monday() {
        // 2026-12-07 is a Monday (day 20794); the Sunday before is in the week before.
        assert_eq!(week_of(20794), week_of(20800));
        assert_eq!(week_of(20793) + 1, week_of(20794));
        assert_eq!(week_of(4), 1);
        assert_eq!(week_of(3), 0);
        assert_eq!(week_of(20794) * 7 - 3, 20794);
    }

    #[test]
    fn the_age_comes_in_four_spans() {
        assert_eq!(age_span(Some(100), 100), "week");
        assert_eq!(age_span(Some(100), 106), "week");
        assert_eq!(age_span(Some(100), 107), "month");
        assert_eq!(age_span(Some(100), 129), "month");
        assert_eq!(age_span(Some(100), 130), "quarter");
        assert_eq!(age_span(Some(100), 190), "quarter");
        assert_eq!(age_span(Some(100), 191), "older");
        // A clock that went back is still the first week.
        assert_eq!(age_span(Some(100), 90), "week");
        assert_eq!(age_span(None, 90), "unknown");
    }

    /// A new installation starts its age today; an update from before the count takes
    /// the day the state folder was made, or none: never the update's day. A day already
    /// kept stays.
    #[test]
    fn the_first_day_is_never_an_updates_day() {
        let none = Value::obj();
        assert_eq!(first_day(&none, false, 500, Some(200)), Some(500));
        assert_eq!(first_day(&none, true, 500, Some(200)), Some(200));
        assert_eq!(first_day(&none, true, 500, None), None);
        assert_eq!(first_day(&none, true, 500, Some(600)), None);
        let kept = json::parse(r#"{"first":300}"#).unwrap();
        assert_eq!(first_day(&kept, false, 500, Some(200)), None);
        assert_eq!(first_day(&kept, true, 500, Some(200)), None);
    }

    /// Opening the workspace notes the day and keeps two weeks of them.
    #[test]
    fn opening_the_workspace_notes_the_day() {
        let monday = 20794;
        let mut st = Value::obj();
        assert!(used_on(&mut st, monday));
        assert!(!used_on(&mut st, monday));
        assert_eq!(st.get("counting").num(), Some(monday as f64));
        assert!(st.get("first").is_null(), "the installer keeps the first day, not the workspace");
        assert!(used_on(&mut st, monday + 1));
        used_on(&mut st, monday + 20);
        assert_eq!(st.get("days").arr().len(), 1, "days older than two weeks go");
        assert_eq!(st.get("counting").num(), Some(monday as f64));
    }

    /// With the count off, the days go with the day the noting started: turned on again,
    /// the week before reads as unknown until a whole week is noted, never as no use.
    #[test]
    fn a_week_with_the_count_off_is_unknown() {
        let monday = 20794;
        let mut st = Value::obj();
        used_on(&mut st, monday - 14);
        used_on(&mut st, monday - 7);
        assert_eq!(days_in_week_before(&st, monday), Some(1));
        assert!(forget_days(&mut st));
        assert!(!forget_days(&mut st), "nothing more to forget");
        used_on(&mut st, monday);
        assert_eq!(days_in_week_before(&st, monday), None);
        assert_eq!(days_in_week_before(&st, monday + 7), Some(1));
    }

    /// The ping goes once a week: the first process to make today's mark tries, a try that
    /// didn't go out waits for the next day, and the week's mark ends it until Monday.
    #[test]
    fn the_weekly_ping_is_due_once_a_week() {
        let dir = std::env::temp_dir().join(format!("corral-test-usage-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let monday = 20794;
        assert!(usage_due(&dir, monday));
        assert!(usage_try(&dir, monday));
        // Another layout opened at the same time, or later that day: no second try.
        assert!(!usage_try(&dir, monday));
        // It didn't go out: the next day tries again, and yesterday's mark goes.
        assert!(usage_due(&dir, monday + 1));
        assert!(usage_try(&dir, monday + 1));
        assert!(!dir.join(format!("usage-try-{monday}")).exists());
        // It went: nothing more that week.
        assert!(make_mark(&dir, "usage-sent-", &sent_mark(&dir, monday + 1)));
        assert!(!usage_due(&dir, monday + 2));
        assert!(!usage_due(&dir, monday + 6));
        // The next Monday it is due again, and the old week's mark goes when this one is made.
        assert!(usage_due(&dir, monday + 7));
        assert!(make_mark(&dir, "usage-sent-", &sent_mark(&dir, monday + 7)));
        assert!(!sent_mark(&dir, monday).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The days of the week before, counted only when they were noted for all of it.
    #[test]
    fn the_days_of_the_week_before() {
        let monday = 20794;
        let mut st = Value::obj();
        let days = |ds: &[i64]| Value::Arr(ds.iter().map(|d| Value::from(*d as f64)).collect());
        st.set("days", days(&[monday - 7, monday - 7, monday - 5, monday - 1, monday, monday - 8]));
        // Noted since Wednesday of the week before: not all of it.
        st.set("counting", ((monday - 5) as f64).into());
        assert_eq!(days_in_week_before(&st, monday + 2), None);
        // Noted since that week's Monday: three days in it (the repeat counts once; the
        // Sunday before it and this Monday are other weeks).
        st.set("counting", ((monday - 7) as f64).into());
        assert_eq!(days_in_week_before(&st, monday + 2), Some(3));
        st.set("days", days(&[]));
        assert_eq!(days_in_week_before(&st, monday), Some(0));
    }

    /// The ping api/installed.js takes as kind "active" (api/_names.test.js reads this same JSON).
    #[test]
    fn the_weekly_ping_says_only_this() {
        let body = usage_body("wsl", "month", Some(3));
        assert_eq!(body, format!(r#"{{"kind":"active","version":"{VERSION}","system":"wsl","age":"month","days":3}}"#));
        assert_eq!(usage_body("macos", "week", None), format!(r#"{{"kind":"active","version":"{VERSION}","system":"macos","age":"week"}}"#));
    }

    /// The installer asks who reviews with the review tab's options, only the installed
    /// reviewers', Claude Code's first, each with its default model (Settings' menu chooses
    /// another): Enter, or anything that isn't a number listed, keeps auto.
    #[test]
    fn the_reviewer_question_offers_what_is_installed() {
        let both = reviewer_options(|_| true);
        assert_eq!(both.iter().map(|o| (o.0, o.1)).collect::<Vec<_>>(), [("claude", "default"), ("agy", "default")]);
        let agy = reviewer_options(|p| p == "agy");
        assert!(agy.len() == 1 && agy[0].0 == "agy", "{agy:?}");
        assert!(reviewer_options(|_| false).is_empty());
        assert_eq!(chosen_reviewer("2\n", &both).map(|o| (o.0, o.1)), Some(("agy", "default")));
        assert_eq!(chosen_reviewer(" 1 ", &both).map(|o| (o.0, o.1)), Some(("claude", "default")));
        for keeps_auto in ["\n", "", "0", "3", "claude", "-1"] {
            assert!(chosen_reviewer(keeps_auto, &both).is_none(), "{keeps_auto:?}");
        }
    }

    /// Asked on a first installation only, when nothing chose a reviewer and one is
    /// installed; the answer saves both settings as corral config does, Enter neither.
    #[test]
    fn the_reviewer_question_is_for_a_first_install_and_saves_the_answer() {
        let both = reviewer_options(|_| true);
        let empty = json::parse("{}").unwrap();
        assert!(reviewer_question_due(&empty, &empty, &both));
        assert!(!reviewer_question_due(&json::parse(r#"{"version":"0.4.1"}"#).unwrap(), &empty, &both), "an update");
        assert!(!reviewer_question_due(&empty, &json::parse(r#"{"review_agent":"auto"}"#).unwrap(), &both), "chosen");
        assert!(reviewer_question_due(&empty, &json::parse(r#"{"review_agent":" "}"#).unwrap(), &both));
        assert!(!reviewer_question_due(&empty, &empty, &[]), "none installed");
        let unreadable = json::parse(&format!(r#"{{"{}":true}}"#, env::UNREADABLE)).unwrap();
        assert!(!reviewer_question_due(&empty, &unreadable, &both), "settings it can't read");

        let start = r#"{"agents":"balanced","review_model":"opus"}"#;
        let mut cfg = json::parse(start).unwrap();
        assert!(!set_reviewer("\n", &both, &mut cfg));
        assert_eq!(cfg.to_json(), start);
        assert!(set_reviewer("2", &both, &mut cfg));
        assert_eq!((cfg.get("review_agent").str(), cfg.get("review_model").str()), (Some("agy"), None));
        assert_eq!(cfg.get("agents").str(), Some("balanced"));
        let mut cfg = json::parse(start).unwrap();
        assert!(set_reviewer("1", &both, &mut cfg));
        assert_eq!((cfg.get("review_agent").str(), cfg.get("review_model").str()), (Some("claude"), None));
        // Chosen while the question waited, or settings it can't read: they stay.
        let mut chosen = json::parse(r#"{"review_agent":"agy"}"#).unwrap();
        assert!(!set_reviewer("2", &both, &mut chosen));
        assert_eq!(chosen.to_json(), r#"{"review_agent":"agy"}"#);
        let mut bad = unreadable.clone();
        assert!(!set_reviewer("2", &both, &mut bad));
    }
}
