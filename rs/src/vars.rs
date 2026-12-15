//! The variables pane (`corral vars --pane`, and the `_vars` popup): the
//! objects of the R or Python session, in tabs, refreshed as they change.
//! The session writes vars.json after every command; this only reads it.

use crate::console;
use crate::env;
use crate::herdr;
use crate::i18n::tr;
use crate::json::{obj, Value};
use crate::term::{clip, out, width, Screen};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, UNIX_EPOCH};

/// The tabs: kind, English name, Spanish name.
const TABS: [(&str, &str, &str); 5] = [
    ("data", "Data", "Datos"),
    ("plotobj", "Plots", "Gráficos"),
    ("value", "Values", "Valores"),
    ("function", "Functions", "Funciones"),
    ("other", "Other", "Otros"),
];

fn tab_name(i: usize) -> &'static str {
    tr(TABS[i].1, TABS[i].2)
}
const LIST_TOP: usize = 5;
const RESET: &str = "\x1b[0m";
const BOLD: &str = "\x1b[1m";

/// Colours from herdr's theme (~/.config/corral/palette.json), with defaults.
pub struct Colors {
    pub accent: String,
    pub text: String,
    pub muted: String,
    pub dim: String,
    pub blue: String,
    pub violet: String,
    pub sel_bg: String,
    seen: f64,
}

fn mtime(path: &Path) -> f64 {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

fn palette_file() -> PathBuf {
    let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| env::home().join(".config"));
    config.join("corral/palette.json")
}


fn hex(p: &Value, key: &str, fallback: (u8, u8, u8)) -> (u8, u8, u8) {
    let Some(h) = p.get(key).str().and_then(|s| s.strip_prefix('#')) else { return fallback };
    let byte = |i: usize| u8::from_str_radix(h.get(i..i + 2).unwrap_or("00"), 16).unwrap_or(0);
    if h.len() == 6 { (byte(0), byte(2), byte(4)) } else { fallback }
}

impl Colors {
    pub fn load() -> Colors {
        let p = env::read_json(&palette_file());
        let fg = |k: &str, d: (u8, u8, u8)| {
            let (r, g, b) = hex(&p, k, d);
            format!("\x1b[38;2;{r};{g};{b}m")
        };
        let (r, g, b) = hex(&p, "selection", (34, 34, 34));
        Colors {
            accent: fg("accent", (224, 123, 83)),
            text: fg("text", (233, 233, 233)),
            muted: fg("muted", (155, 155, 155)),
            dim: fg("dim", (100, 100, 100)),
            blue: fg("blue", (121, 168, 255)),
            violet: fg("violet", (178, 148, 255)),
            sel_bg: format!("\x1b[48;2;{r};{g};{b}m"),
            seen: mtime(&palette_file()),
        }
    }

    /// The theme changed since these were read (herdr's theme follows into palette.json).
    pub fn changed(&self) -> bool {
        mtime(&palette_file()) != self.seen
    }

    fn icon(&self, kind: &str) -> (&str, &str) {
        match kind {
            "data" => (&self.blue, "▦"),
            "plotobj" => (&self.accent, "◇"),
            "function" => (&self.violet, "ƒ"),
            "value" => (&self.dim, "•"),
            _ => (&self.dim, "◇"),
        }
    }
}

fn fmt_bytes(n: Option<f64>) -> String {
    let Some(mut n) = n else { return String::new() };
    for unit in ["B", "KB", "MB", "GB"] {
        if n < 1024.0 || unit == "GB" {
            return if unit == "B" || n >= 10.0 { format!("{n:.0} {unit}") } else { format!("{n:.1} {unit}") };
        }
        n /= 1024.0;
    }
    String::new()
}

/// The session of the console that's showing in this workspace (follows restarts and the R/Python switch).
/// The session of the console in view, and the workspace's panes it was found among.
fn resolve_session() -> (Option<PathBuf>, Vec<Value>) {
    let ws = env::current_workspace();
    let Ok(panes) = herdr::panes(ws.as_deref()) else { return (None, Vec::new()) };
    (session_among(ws.as_deref(), &panes), panes)
}

fn session_among(ws: Option<&str>, panes: &[Value]) -> Option<PathBuf> {
    let ws = ws.map(String::from);
    let lang = env::active_lang(ws.as_deref(), panes);
    let label = format!("corral:{lang}");
    let console = herdr::labeled(panes, &label).map(|p| herdr::pane_id(p).to_string()).or_else(|| {
        herdr::panes(None).ok().and_then(|all| herdr::labeled(&all, &label).map(|p| herdr::pane_id(p).to_string()))
    });
    let sessions = env::sessions();
    if let Some(console) = console {
        return sessions.iter().find(|s| s.get("pane_id").str() == Some(&console))
            .and_then(|s| s.get("dir").str().map(PathBuf::from));
    }
    let wanted = std::env::var("CORRAL_SESSION").ok();
    if let Some(s) = sessions.iter().find(|s| wanted.is_some() && s.get("id").str() == wanted.as_deref()) {
        return s.get("dir").str().map(PathBuf::from);
    }
    let same: Vec<&Value> = sessions.iter().filter(|s| ws.is_some() && s.get("workspace_id").str() == ws.as_deref()).collect();
    let pool: Vec<&Value> = if same.is_empty() { sessions.iter().collect() } else { same };
    pool.into_iter().max_by(|a, b| a.get("started").num().unwrap_or(0.0).total_cmp(&b.get("started").num().unwrap_or(0.0)))
        .and_then(|s| s.get("dir").str().map(PathBuf::from))
}

struct Viewer {
    session: Option<PathBuf>,
    follow: bool,
    keep_open: bool,
    items: Vec<Value>,
    meta: Value,
    rev: Option<f64>,
    tab: usize,
    tab_chosen: bool,
    sel: usize,
    top: usize,
    query: String,
    typing: bool,
    status: String,
    tab_spans: Vec<(usize, usize)>,
    row_items: Vec<(usize, usize)>,
    colors: Colors,
    theme_asked: Option<Instant>,
    /// A newer Corral, from the daily check: the hint row says so until you update.
    newer: Option<String>,
    /// Days since Corral last looked for a newer version, after a month without a look
    /// (the sensitive profile has no daily check): the same row says so.
    remind: Option<u64>,
    newer_at: Instant,
    /// The security profile this session runs under (crate::profile), in the header, and
    /// when Corral's settings last changed (where the profiles live), to follow a change.
    profile: &'static str,
    settings_seen: f64,
    /// The workspace's panes, from the last look for the console in view.
    panes: Vec<Value>,
    /// The agent pane's border, as herdr took it from this pane.
    border: Border,
    /// The details are in the agent pane's border, so the header leaves them out.
    bordered: bool,
    /// The script pane's border, with the git branch, as herdr took it from this pane.
    script_border: Border,
    /// The agent pane, its agent and what its border says about the agent's own shell
    /// commands, when it runs them without asking you (herdr::agent_permissions); what that
    /// was looked up for (the pane, the agent and its session there) and when.
    own: Option<(String, &'static str, String)>,
    own_for: String,
    own_at: Instant,
}

/// What came of asking herdr to set or clear a title.
#[derive(Debug, PartialEq)]
enum Report {
    Done,
    /// The pane is gone: nothing left to clear there.
    Gone,
    /// An older herdr, without pane titles.
    Unsupported,
    /// Anything else (herdr busy, restarting): asked again on the next second.
    Retry,
}

fn report(result: &Result<Value, String>) -> Report {
    match result {
        Ok(_) => Report::Done,
        Err(e) if e.contains("unknown variant") => Report::Unsupported,
        Err(e) if e.contains("not found") => Report::Gone,
        Err(_) => Report::Retry,
    }
}

/// A pane and the title it should show.
type Title = (String, String);

/// The titles this pane gave herdr: the one it shows now, those still to be taken back
/// from panes that are no longer the target, and whether herdr knows titles at all.
#[derive(Default)]
struct Border {
    titled: Option<Title>,
    /// The last title sent without an answer: herdr may show it.
    attempted: Option<Title>,
    cleanup: Vec<String>,
    no_titles: bool,
}

impl Border {
    /// Move the border toward `want` (None: no border anywhere), given the title herdr
    /// shows on `want`'s pane now (`shown`, from its pane list). A title left on another
    /// pane is taken back first, and kept to take back on the next step if herdr didn't;
    /// then `want` is set, if herdr doesn't show it already. `ask(pane, Some(text))` sets
    /// a title and `ask(pane, None)` clears it. True only when herdr shows `want`, so the
    /// header keeps the details while a change waits.
    fn step(&mut self, want: Option<&Title>, shown: Option<&str>, ask: &mut dyn FnMut(&str, Option<&str>) -> Result<Value, String>) -> bool {
        if self.no_titles {
            return false;
        }
        let target = want.map(|w| w.0.as_str());
        if let Some((old, _)) = self.titled.take_if(|(p, _)| target != Some(p.as_str())) {
            self.cleanup.push(old);
        }
        // A title sent without an answer that herdr shows on the target did reach it: it is
        // this pane's, not another source's.
        self.attempted.take_if(|(p, _)| target != Some(p.as_str()));
        if let Some(a) = self.attempted.take_if(|(_, t)| shown == Some(t.as_str())) {
            self.cleanup.retain(|p| *p != a.0);
            self.titled = Some(a);
        }
        // herdr no longer shows the title it took (another variables pane cleared it, herdr
        // started again): set it again.
        if self.titled.is_some() && shown.is_none_or(str::is_empty) {
            self.titled = None;
        }
        // The target isn't cleared: its title, set below, replaces any. It stays here to
        // take back until herdr takes that title.
        self.cleanup.retain(|p| target == Some(p.as_str())
            || !matches!(report(&ask(p, None)), Report::Done | Report::Gone | Report::Unsupported));
        let Some(w) = want else { return false };
        // Another source wrote its title over this one: it isn't replaced, not even when the
        // details change, and the header keeps them.
        let overwritten = self.titled.as_ref()
            .is_some_and(|(_, mine)| shown.is_some_and(|s| !s.is_empty() && s != mine));
        let mut taken = false;
        if self.titled.as_ref() != Some(w) && !overwritten {
            match report(&ask(&w.0, Some(&w.1))) {
                Report::Done => {
                    self.cleanup.retain(|p| *p != w.0);
                    self.titled = Some(w.clone());
                    self.attempted = None;
                    taken = true;
                }
                Report::Unsupported => self.no_titles = true,
                // The request may have reached herdr: the pane stays to take back, and the
                // text is kept to know it if herdr shows it.
                Report::Retry => {
                    if !self.cleanup.contains(&w.0) {
                        self.cleanup.push(w.0.clone());
                    }
                    self.attempted = Some(w.clone());
                }
                Report::Gone => {}
            }
        }
        // Another source's title, if herdr shows that one instead, isn't fought over: the
        // header keeps the details.
        self.titled.as_ref() == Some(w) && (taken || shown == Some(w.1.as_str()))
    }

    /// Every title this pane gave, to take back when it closes.
    fn all(&self) -> Vec<String> {
        let mut all: Vec<String> = self.titled.iter().map(|(p, _)| p.clone()).collect();
        all.extend(self.cleanup.iter().filter(|p| !all.contains(p)).cloned().collect::<Vec<_>>());
        all
    }
}

/// Set (`Some(text)`) or clear (None) a pane's title in herdr.
fn ask_herdr(pane: &str, text: Option<&str>) -> Result<Value, String> {
    let mut params = obj(vec![("pane_id", pane.into()), ("source", "corral".into())]);
    match text {
        Some(t) => params.set("title", t.into()),
        None => params.set("clear_title", true.into()),
    }
    herdr::call("pane.report_metadata", params)
}

/// The agent's pane of this workspace's layout, as `corral layout` saved it.
fn agent_pane_of(ws: Option<&str>) -> Option<String> {
    let state = env::read_json(&env::layout_file());
    let mine = state.get(&env::ws_key(ws));
    mine.get("agent_pane").str().or_else(|| crate::layout::agent_pane(mine)).map(String::from)
}

/// The console's language and version, once its session is known: "R 4.6.1".
fn language(meta: &Value) -> Option<String> {
    if meta.get("id").is_null() {
        return None;
    }
    Some(if meta.get("lang").str() == Some("python") {
        format!("Python {}", meta.get("python_version").str().unwrap_or(""))
    } else {
        format!("R {}", meta.get("r_version").str().unwrap_or(""))
    })
}

/// A path under your home folder as ~/…; any other as it is.
fn tilde(path: &str) -> String {
    let home = env::home().to_string_lossy().trim_end_matches('/').to_string();
    match path.strip_prefix(&home) {
        Some("") if !home.is_empty() => "~".into(),
        Some(rest) if !home.is_empty() && rest.starts_with('/') => format!("~{rest}"),
        _ => path.to_string(),
    }
}

/// The longest title herdr keeps (0.9.5): longer ones are cut there.
const TITLE_MAX: usize = 80;

/// Text without control characters or spaces at either end, as herdr keeps a title.
fn clean(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).collect::<String>().trim().to_string()
}

/// A title as herdr keeps it: clean, and at most TITLE_MAX characters. Comparing with what
/// herdr shows needs the same string.
fn as_herdr_keeps(s: &str) -> String {
    clean(s).chars().take(TITLE_MAX).collect()
}

/// `folder` in at most `room` characters: its last parts, after "…/" ("~/…/" in your
/// home), as many as fit; the end of its last part if not even that fits.
fn shorten(folder: &str, room: usize) -> String {
    let len = |s: &str| s.chars().count();
    if len(folder) <= room {
        return folder.to_string();
    }
    let lead = if folder.starts_with("~/") { "~/…/" } else { "…/" };
    let parts: Vec<&str> = folder.trim_start_matches("~/").split('/').filter(|p| !p.is_empty()).collect();
    for keep in (1..parts.len()).rev() {
        let tail = format!("{lead}{}", parts[parts.len() - keep..].join("/"));
        if len(&tail) <= room {
            return tail;
        }
    }
    let last = parts.last().copied().unwrap_or(folder);
    let take = room.saturating_sub(1);
    format!("…{}", last.chars().skip(len(last).saturating_sub(take)).collect::<String>())
}

/// What the agent pane's border says: the agent (herdr shows this title in place of the
/// agent's name), how it runs its own shell commands when it doesn't ask you first (`own`:
/// the agent found and the word, "doesn't ask permission" or its mode), the profile in
/// effect, the console's language and the project's folder, shortened from its start so
/// the title fits in what herdr keeps.
fn border_title(agent: Option<&str>, own: Option<(&str, &str)>, profile: &str, meta: &Value, folder: &str) -> String {
    let folder = tilde(meta.get("cwd").str().unwrap_or(folder));
    let profile = trf!("profile: {}", "perfil: {}", crate::profile::shown(profile));
    let head = [agent.or(own.map(|o| o.0)).map(String::from), own.map(|o| o.1.to_string()), Some(profile), language(meta)].into_iter().flatten()
        .filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ");
    let room = TITLE_MAX.saturating_sub(head.chars().count() + 3);
    // Whole until shortened: its end is the part that names the project.
    let folder = clean(&folder);
    let title = if folder.is_empty() || room < 8 { head } else { format!("{head} · {}", shorten(&folder, room)) };
    as_herdr_keeps(&title)
}

/// Where a repository's HEAD points: a branch, or a commit when it is on none.
#[derive(Debug, PartialEq)]
enum Head {
    Branch(String),
    Detached(String),
}

/// HEAD of the repository that holds `folder`, the nearest `.git` above it as git finds
/// it: a folder, or the file a worktree or submodule has, naming the folder that is.
/// Read from the files, without running git, so asking every second costs nothing.
fn git_head(folder: &Path) -> Option<Head> {
    let mut dir = Some(folder);
    while let Some(d) = dir {
        let dot = d.join(".git");
        if let Ok(meta) = std::fs::metadata(&dot) {
            let git_dir = if meta.is_dir() {
                dot
            } else {
                let text = small_text(&dot)?;
                let named = Path::new(text.lines().next()?.strip_prefix("gitdir:")?.trim());
                if named.is_absolute() { named.to_path_buf() } else { d.join(named) }
            };
            return head_of(&small_text(&git_dir.join("HEAD"))?);
        }
        dir = d.parent();
    }
    None
}

/// A small, regular file's text. Git's HEAD and a worktree's `.git` file are one line,
/// so anything else in their place (a FIFO that would never return, a huge file) is
/// left unread instead of holding up the pane.
fn small_text(path: &Path) -> Option<String> {
    use std::io::Read;
    if !std::fs::metadata(path).ok()?.is_file() {
        return None;
    }
    // At most one byte past the limit, also if the file grew since its size was read.
    let mut text = String::new();
    std::fs::File::open(path).ok()?.take(4097).read_to_string(&mut text).ok()?;
    (text.len() <= 4096).then_some(text)
}

/// What a HEAD file says: "ref: refs/heads/main" is the branch main; a commit's hash, no
/// branch (shown by its first seven characters, as git does).
fn head_of(text: &str) -> Option<Head> {
    let text = text.trim();
    if let Some(r) = text.strip_prefix("ref:") {
        let r = r.trim();
        let name = r.strip_prefix("refs/heads/").unwrap_or(r);
        return (!name.is_empty()).then(|| Head::Branch(name.to_string()));
    }
    (text.len() >= 7 && text.chars().all(|c| c.is_ascii_hexdigit())).then(|| Head::Detached(text[..7].to_string()))
}

/// The script pane's border: what it is and the branch, which herdr shows in place of the
/// pane's name.
fn script_title(head: &Head) -> String {
    as_herdr_keeps(&match head {
        Head::Branch(b) => trf!("script · branch: {}", "script · rama: {}", clean(b)),
        Head::Detached(c) => trf!("script · no branch, at commit {c}", "script · sin rama, en el commit {c}"),
    })
}

/// Closing the variables pane takes its details out of the agent's border, which shows
/// the agent's name again.
impl Drop for Viewer {
    fn drop(&mut self) {
        for pane in self.border.all().into_iter().chain(self.script_border.all()) {
            let _ = ask_herdr(&pane, None);
        }
    }
}

impl Viewer {
    fn load(&mut self) -> bool {
        if self.follow {
            let (found, panes) = resolve_session();
            self.panes = panes;
            if found != self.session {
                self.session = found;
                self.rev = None;
                self.items.clear();
                self.meta = Value::obj();
                self.sel = 0;
            }
        }
        let Some(dir) = &self.session else {
            let changed = !self.items.is_empty() || self.rev.is_some();
            self.rev = None;
            self.items.clear();
            return changed;
        };
        let file = dir.join("vars.json");
        if !file.is_file() {
            let changed = !self.items.is_empty() || self.rev.is_some();
            self.rev = None;
            self.items.clear();
            return changed;
        }
        let m = mtime(&file);
        if Some(m) == self.rev {
            return false;
        }
        self.rev = Some(m);
        self.items = env::read_json(&file).get("vars").arr().to_vec();
        self.meta = env::read_json(&dir.join("meta.json"));
        true
    }

    /// herdr's theme changed: have the palette rewritten, and pick it up when it is.
    fn palette_changed(&mut self) -> bool {
        let p = env::read_json(&palette_file());
        let source = p.get("source_mtime").num().unwrap_or(0.0);
        let changed = crate::theme::sources_mtime();
        if changed > 0.0 && (changed - source).abs() > 1e-3 && self.theme_asked.map(|t| t.elapsed() > Duration::from_secs(10)).unwrap_or(true) {
            self.theme_asked = Some(Instant::now());
            crate::theme::apply();
        }
        if mtime(&palette_file()) != self.colors.seen {
            self.colors = Colors::load();
            return true;
        }
        false
    }

    fn matches(&self, v: &Value) -> bool {
        let q = self.query.to_lowercase();
        q.is_empty() || v.get("name").str().unwrap_or("").to_lowercase().contains(&q)
            || v.get("class").str().unwrap_or("").to_lowercase().contains(&q)
    }

    fn in_tab(&self, i: usize) -> Vec<&Value> {
        let kind = TABS[i].0;
        let mut shown: Vec<&Value> = self.items.iter().filter(|v| v.get("kind").str() == Some(kind) && self.matches(v)).collect();
        shown.sort_by_key(|v| v.get("name").str().unwrap_or("").to_lowercase());
        shown
    }

    /// Put the profile, the console's language and the folder in the agent pane's border,
    /// when they change (one herdr request then, none otherwise). Only the layout's pane
    /// does: a popup has no agent beside it. Without a border to put them in (no agent
    /// pane, an older herdr, a console of another workspace) they stay in the header. True
    /// when the header must be drawn again, because they moved in or out of it.
    fn update_title(&mut self) -> bool {
        let before = self.bordered;
        self.check_own();
        let want = self.wanted_title();
        let shown = want.as_ref().and_then(|(pane, _)| self.panes.iter().find(|p| herdr::pane_id(p) == pane))
            .and_then(|p| p.get("title").str()).map(String::from);
        self.bordered = self.border.step(want.as_ref(), shown.as_deref(), &mut ask_herdr);
        // The script's border, with the branch: the header never shows it, so it changes
        // nothing here.
        // Where herdr can't title panes, the repository isn't read at all.
        let want = if self.script_border.no_titles { None } else { self.wanted_script_title() };
        let shown = want.as_ref().and_then(|(pane, _)| self.panes.iter().find(|p| herdr::pane_id(p) == pane))
            .and_then(|p| p.get("title").str()).map(String::from);
        self.script_border.step(want.as_ref(), shown.as_deref(), &mut ask_herdr);
        before != self.bordered
    }

    /// The script pane of this workspace and what its border says: the git branch of the
    /// folder it was opened in, read from the repository each second, so a branch changed
    /// anywhere (a shell, the agent) shows within a second. Outside a repository, None:
    /// herdr shows the pane's name again.
    fn wanted_script_title(&self) -> Option<Title> {
        if !self.follow {
            return None;
        }
        let pane = herdr::labeled(&self.panes, "corral:script")?;
        let folder = pane.get("cwd").str().map(PathBuf::from).or_else(|| std::env::current_dir().ok())?;
        Some((herdr::pane_id(pane).to_string(), script_title(&git_head(&folder)?)))
    }

    /// How the agent in this workspace's agent pane runs its own shell commands: looked up
    /// again when another agent or session shows there, and every 10 seconds (one herdr
    /// request, the command lines of its processes and a few small settings files).
    fn check_own(&mut self) {
        if !self.follow {
            return;
        }
        let pane = agent_pane_of(env::current_workspace().as_deref());
        let found = pane.as_deref().and_then(|id| self.panes.iter().find(|p| herdr::pane_id(p) == id));
        let key = found.map(|p| format!("{} {} {}", herdr::pane_id(p), p.get("agent").str().unwrap_or(""),
                                         p.get("agent_session").get("value").str().unwrap_or(""))).unwrap_or_default();
        if key != self.own_for || self.own_at.elapsed() >= Duration::from_secs(10) {
            self.own = found.and_then(|p| {
                let pane = herdr::pane_id(p);
                let a = herdr::agent_permissions(pane)?;
                a.border_word().map(|w| (pane.to_string(), a.agent, w))
            });
            self.own_for = key;
            self.own_at = Instant::now();
        }
    }

    /// The agent pane of this workspace and what its border should say, when there is one
    /// and the session shown is this workspace's.
    fn wanted_title(&self) -> Option<Title> {
        if !self.follow {
            return None;
        }
        // A session goes in this agent's border only when its console is a pane of this
        // workspace: one found elsewhere (the fallback when this one has none), or with no
        // pane to tell, keeps its details in this pane's header.
        let here = |id: &str| self.panes.iter().any(|p| herdr::pane_id(p) == id);
        if !self.meta.get("id").is_null() && !self.meta.get("pane_id").str().is_some_and(here) {
            return None;
        }
        let pane = agent_pane_of(env::current_workspace().as_deref())?;
        let agent = self.panes.iter().find(|p| herdr::pane_id(p) == pane)?.get("agent").str().map(String::from);
        let folder = std::env::current_dir().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default();
        // Only what was looked up for this pane: the layout may have changed in between.
        let own = self.own.as_ref().filter(|(at, _, _)| *at == pane).map(|(_, a, w)| (*a, w.as_str()));
        let text = border_title(agent.as_deref(), own, self.profile, &self.meta, &folder);
        Some((pane, text))
    }

    fn first_useful_tab(&self) -> usize {
        (0..TABS.len()).find(|&i| !self.in_tab(i).is_empty()).unwrap_or(0)
    }

    /// The profile of the session shown, as the agents' requests to it get it.
    fn current_profile(&self) -> &'static str {
        match (&self.session, self.meta.get("id").is_null()) {
            (Some(dir), false) => crate::profile::session_rules(dir, &self.meta).profile,
            _ => crate::profile::folder_rules(&std::env::current_dir().unwrap_or_else(|_| env::home())).profile,
        }
    }

    fn render(&mut self, scr: &Screen) {
        let (cols, rows) = scr.size();
        let c = &self.colors;
        let wide = cols >= 70;
        let vs: Vec<Value> = self.in_tab(self.tab).into_iter().cloned().collect();
        let mut f = String::from("\x1b[2J\x1b[H");

        let n_vars = self.items.iter().filter(|v| self.matches(v)).count();
        let plural = if n_vars == 1 { "" } else { "s" };
        let count = trf!("{n_vars} object{plural}", "{n_vars} objeto{plural}");
        f += &format!("\x1b[1;2H{}▸▸{RESET} {}{BOLD}Variables{RESET}", c.accent, c.text);
        // In the layout, the profile, the language and the folder are in the agent pane's
        // border (update_title). Without one (a popup, no agent pane, an older herdr) they
        // go here, the profile first so it is never the part clipped, in the accent colour
        // when it is sensitive.
        if !self.bordered {
            let m = &self.meta;
            let cwd = tilde(m.get("cwd").str().unwrap_or(""));
            let where_ = [language(m).unwrap_or_default(), cwd].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ");
            // Named as what it is: "open" alone reads like a state of something else.
            let profile = trf!("profile: {}", "perfil: {}", crate::profile::shown(self.profile));
            let pcolor = if self.profile == "sensitive" { &c.accent } else { &c.muted };
            f += &format!("  {pcolor}{profile}{RESET}{} · {}{RESET}", c.dim,
                          clip(&where_, cols.saturating_sub(width(&count) + width(&profile) + 22)));
        }
        f += &format!("\x1b[1;{}H{}{count}{RESET}", cols.saturating_sub(width(&count)).max(1), c.muted);

        // Tab bar
        let mut x = 2;
        self.tab_spans.clear();
        let mut bar = String::new();
        for i in 0..TABS.len() {
            let n = self.in_tab(i).len();
            let text = format!(" {} {n} ", tab_name(i));
            let piece = if i == self.tab {
                format!("{}{}{BOLD}{text}{RESET}", c.sel_bg, c.accent)
            } else if n == 0 {
                format!("{}{text}{RESET}", c.dim)
            } else {
                format!("{}{text}{RESET}", c.muted)
            };
            self.tab_spans.push((x, x + width(&text) - 1));
            bar += &piece;
            bar.push(' ');
            x += width(&text) + 1;
        }
        f += &format!("\x1b[3;2H{bar}");
        let (a, b) = self.tab_spans[self.tab];
        f += &format!("\x1b[4;1H{}{}{RESET}", c.dim, "─".repeat(cols));
        f += &format!("\x1b[4;{a}H{}{}{RESET}", c.accent, "━".repeat(b - a + 1));

        if self.rev.is_none() {
            let msg = if self.follow {
                tr("Waiting for the console's session (R or Python)…", "Esperando la sesión de la consola (R o Python)…")
            } else {
                tr("This session doesn't publish variables.", "Esta sesión no publica variables.")
            };
            f += &format!("\x1b[6;3H{}{}{RESET}", c.muted, clip(msg, cols.saturating_sub(4)));
        }

        let area = rows.saturating_sub(LIST_TOP + 1);
        if self.sel < self.top {
            self.top = self.sel.saturating_sub(1);
        } else if self.sel >= self.top + area {
            self.top = self.sel + 1 - area;
        }
        self.row_items.clear();
        for (row, i) in (self.top..vs.len()).take(area).enumerate() {
            let v = &vs[i];
            let kind = v.get("kind").str().unwrap_or("other");
            let (color, icon) = c.icon(kind);
            let preview = v.get("preview").str().unwrap_or("").to_string();
            let size = fmt_bytes(v.get("size").num());
            let class = v.get("class").str().unwrap_or("");
            let meta_txt = if wide { if size.is_empty() { class.to_string() } else { format!("{class} · {size}") } } else { String::new() };
            let right = clip(&preview, (cols / 3).max(8));
            let name = clip(v.get("name").str().unwrap_or(""), cols.saturating_sub(width(&right) + width(&meta_txt) + 10).max(6));
            let pad = (cols as i64 - 6 - width(&name) as i64 - width(&right) as i64
                       - if meta_txt.is_empty() { 0 } else { width(&meta_txt) as i64 + 2 } - 1).max(1) as usize;
            let tail = if meta_txt.is_empty() { String::new() } else { format!("  {}{meta_txt}{RESET}", c.dim) };
            let body = format!("{color}{icon}{RESET} {}{BOLD}{name}{RESET}{}{}{right}{RESET}{tail}", c.text, " ".repeat(pad), c.muted);
            let y = row + LIST_TOP + 1;
            self.row_items.push((y, i));
            if i == self.sel {
                f += &format!("\x1b[{y};1H{sel}\x1b[2K {}▸{RESET}{sel} {body}{sel}\x1b[K{RESET}", c.accent, sel = c.sel_bg);
            } else {
                f += &format!("\x1b[{y};1H   {body}");
            }
        }
        if self.rev.is_some() && vs.is_empty() {
            let empty = if self.query.is_empty() {
                let name = tab_name(self.tab).to_lowercase();
                if self.tab == TABS.len() - 1 {
                    trf!("No other objects in the session.", "No hay {name} en la sesión.")
                } else {
                    trf!("No {name} in the session.", "No hay {name} en la sesión.")
                }
            } else {
                tr("No object matches.", "Ningún objeto coincide.").to_string()
            };
            f += &format!("\x1b[{};4H{}{empty}{RESET}", LIST_TOP + 2, c.muted);
        }

        let kind = vs.get(self.sel).and_then(|v| v.get("kind").str()).unwrap_or("");
        let action = match kind {
            "data" => tr("Enter table · m Mirador", "Enter tabla · m Mirador"),
            "plotobj" => tr("Enter draw", "Enter dibujar"),
            _ => tr("Enter show", "Enter ver"),
        };
        let hint = if self.typing {
            trf!("/{}▏  ↑↓ select · Enter open · ctrl+o Mirador · Esc done", "/{}▏  ↑↓ elegir · Enter abrir · ctrl+o Mirador · Esc terminar", self.query)
        } else if !self.status.is_empty() {
            self.status.clone()
        } else {
            let quit = if self.keep_open { "" } else { tr(" · q quit", " · q salir") };
            trf!("←/→ tabs · ↑↓ move · {action} · / search{quit} · ctrl+b space shortcuts",
                 "←/→ pestañas · ↑↓ mover · {action} · / buscar{quit} · ctrl+b space atajos")
        };
        // A newer Corral goes first on that row, in the accent colour, until you update.
        let news = match (&self.newer, self.remind, self.typing || !self.status.is_empty()) {
            (_, _, true) => String::new(),
            (Some(v), _, _) => trf!("Corral {v} is out: ctrl+b space → Update", "Salió Corral {v}: ctrl+b space → Actualizar"),
            // Short, to fit a narrow pane, as the notice above does.
            (None, Some(d), _) => trf!("No update check in {d} days: ctrl+b space → Update", "{d} días sin revisar: ctrl+b space → Actualizar"),
            (None, None, _) => String::new(),
        };
        let room = cols.saturating_sub(2);
        if news.is_empty() {
            f += &format!("\x1b[{rows};1H\x1b[2K {}{}{RESET}", c.dim, clip(&hint, room));
        } else {
            let news = clip(&news, room);
            let rest = room.saturating_sub(width(&news) + 3);
            let tail = if rest > 8 { format!("{} · {}{RESET}", c.dim, clip(&hint, rest)) } else { String::new() };
            f += &format!("\x1b[{rows};1H\x1b[2K {}{news}{RESET}{tail}", c.accent);
        }
        out(&f);
    }

    /// Enter on an object: a table opens, a plot is drawn, anything else is shown in the console.
    /// `m` (mirador) opens a table in Mirador instead of the terminal viewer.
    fn act(&self, v: &Value, mirador: bool) -> String {
        let name = v.get("name").str().unwrap_or("").to_string();
        let kind = v.get("kind").str().unwrap_or("");
        let Some(dir) = &self.session else { return String::new() };
        if kind == "plotobj" {
            return format!("{name}: {}", crate::plots::show_plot_object(dir, &name));
        }
        if mirador && kind != "data" {
            return tr("only tables open in Mirador", "solo las tablas se abren en Mirador").into();
        }
        let Some(pane) = self.meta.get("pane_id").str() else { return String::new() };
        let code = if self.meta.get("lang").str() == Some("python") {
            match kind {
                "data" if mirador => format!("View({name}, mirador=True)"),
                "data" => format!("View({name})"),
                "function" => format!("{name}?"),
                _ => name.clone(),
            }
        } else {
            let quoted = format!("`{}`", name.replace('`', "\\`"));
            match kind {
                "data" if mirador => format!("View({quoted}, mirador = TRUE)"),
                "data" => format!("View({quoted})"),
                _ => format!("str({quoted})"),
            }
        };
        match herdr::send_text(pane, &format!("{code}\r")) {
            Ok(_) => trf!("{code} sent to the console", "{code} enviado a la consola"),
            Err(_) => tr("couldn't send it to the console", "no pude enviar a la consola").into(),
        }
    }
}

/// The lines message_screen draws: its title, its body and how to close it. The body may
/// carry text from elsewhere, like a DuckDB error that names the file, so each control
/// character shows as a space and none reaches the terminal.
fn message_lines(title: &str, body: &str, c: &Colors) -> Vec<String> {
    let printable = |s: &str| s.chars().map(|ch| if ch.is_control() { ' ' } else { ch }).collect::<String>();
    std::iter::once(format!("{}{BOLD}{}{RESET}", c.text, printable(title))).chain(std::iter::once(String::new()))
        .chain(body.lines().map(|l| format!("{}{}{RESET}", c.muted, printable(l))))
        .chain([String::new(), format!("{}{}{RESET}", c.dim, tr("q to close", "q para cerrar"))]).collect()
}

pub fn message_screen(title: &str, body: &str) {
    let Some(scr) = Screen::enter(false) else { return };
    let c = Colors::load();
    let mut last = (0, 0);
    loop {
        let size = scr.size();
        if size != last {
            last = size;
            let lines = message_lines(title, body, &c);
            let top = size.1.saturating_sub(lines.len()) / 2;
            let mut f = String::from("\x1b[2J");
            for (i, l) in lines.iter().enumerate() {
                f += &format!("\x1b[{};3H{l}", top + i + 1);
            }
            out(&f);
        }
        if let Some(k) = scr.key(500) {
            if ["q", "esc", "enter", "quit"].contains(&k.as_str()) {
                return;
            }
        }
    }
}

fn usage() -> String {
    format!("{}: corral vars [--json [--lang r|python]] [--split] [--pane] [--inline]", tr("usage", "uso"))
}

/// `corral vars`: the variables as a popup over the terminal (or here with
/// --inline), as JSON for agents (--json), or as the layout's permanent pane
/// (--pane, which --split adds under the R console). `corral _vars` is the popup itself.
pub fn run(args: &[String], _all: &[String], popup: bool) -> Result<(), String> {
    let (mut json, mut split, mut pane_mode, mut inline, mut lang) = (false, false, false, false, None::<String>);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--json" => json = true,
            "--split" => split = true,
            "--pane" => pane_mode = true,
            "--inline" => inline = true,
            "--lang" => lang = it.next().cloned().filter(|l| l == "r" || l == "python"),
            "-h" | "--help" => {
                println!("{}", usage());
                return Ok(());
            }
            other => return Err(trf!("unknown option {other}\n{}", "opción desconocida {other}\n{}", usage())),
        }
    }
    if json {
        return print_json(lang.as_deref());
    }
    if split {
        return split_pane().map(|_| ());
    }
    if !popup && !pane_mode {
        // The popup over the terminal (in herdr), or the viewer right here.
        let dir = console::pick_session().and_then(|s| s.get("dir").str().map(String::from)).unwrap_or_default();
        if env::in_herdr() && !inline {
            return open_popup("vars", &[("CORRAL_SESSION_DIR", &dir)]);
        }
        std::env::set_var("CORRAL_SESSION_DIR", &dir);
        return run(&[], &[], true);
    }
    let session = if popup { std::env::var_os("CORRAL_SESSION_DIR").filter(|d| !d.is_empty()).map(PathBuf::from) } else { None };
    if popup && session.is_none() {
        message_screen(tr("There is no Corral session", "No hay una sesión de Corral"),
                       tr("Open R or Python with ctrl+b a.", "Abre R o Python con ctrl+b a."));
        return Ok(());
    }
    let mut v = Viewer {
        session, follow: !popup, keep_open: !popup, items: Vec::new(), meta: Value::obj(), rev: None,
        tab: 0, tab_chosen: false, sel: 0, top: 0, query: String::new(), typing: false, status: String::new(),
        tab_spans: Vec::new(), row_items: Vec::new(), colors: Colors::load(), theme_asked: None,
        newer: crate::install::newer_version(), remind: crate::install::check_reminder(), newer_at: Instant::now(), profile: "standard",
        settings_seen: mtime(&crate::theme::corral_config_file()), panes: Vec::new(),
        border: Border::default(), bordered: false, script_border: Border::default(),
        own: None, own_for: String::new(), own_at: Instant::now(),
    };
    v.load();
    v.profile = v.current_profile();
    v.update_title();
    v.tab = v.first_useful_tab();
    let Some(scr) = Screen::enter(true) else { return Err(tr("not a terminal", "no hay una terminal").into()) };
    let mut size = scr.size();
    v.render(&scr);
    let mut last_check = Instant::now();
    let mut spanish = crate::i18n::es();
    let mut dirty = false;
    loop {
        // Once a second, also while keys arrive (a held arrow key): what other processes
        // change, such as the data, the profile or a branch, still reaches the pane. It
        // runs before the next key is read, never between reading a key and handling it,
        // so Enter opens the object that was selected on the list shown.
        if last_check.elapsed() >= Duration::from_secs(1) {
            last_check = Instant::now();
            let loaded = v.load();
            let mut changed = loaded;
            changed |= v.palette_changed();
            // The profile follows a change at once: the settings (a profile, from the
            // palette or corral profile) or the session (it moved, or was marked sensitive).
            let settings = mtime(&crate::theme::corral_config_file());
            if loaded || settings != v.settings_seen {
                v.settings_seen = settings;
                let profile = v.current_profile();
                changed |= profile != v.profile;
                v.profile = profile;
            }
            // The language switched (corral config language): draw in the new one.
            if crate::i18n::es() != spanish {
                spanish = !spanish;
                changed = true;
            }
            // A newer Corral (found once a day) or one just installed: three small
            // files, read every 10 s.
            if v.newer_at.elapsed() >= Duration::from_secs(10) {
                v.newer_at = Instant::now();
                let newer = crate::install::newer_version();
                changed |= newer != v.newer;
                v.newer = newer;
                let remind = crate::install::check_reminder();
                changed |= remind != v.remind;
                v.remind = remind;
                // The profile too, for what the settings' file doesn't show (the session's
                // folder, from the process itself).
                let profile = v.current_profile();
                changed |= profile != v.profile;
                v.profile = profile;
            }
            changed |= v.update_title();
            if changed {
                if !v.tab_chosen && v.in_tab(v.tab).is_empty() {
                    v.tab = v.first_useful_tab();
                }
                v.sel = v.sel.min(v.in_tab(v.tab).len().saturating_sub(1));
                v.render(&scr);
            }
        }
        // Draw once the input that already arrived is handled: a burst of wheel
        // events or key repeat must not queue a redraw (and a query) for each one.
        if dirty && !scr.has_input() {
            v.render(&scr);
            dirty = false;
        }
        let key = scr.key(300);
        if scr.size() != size {
            size = scr.size();
            v.render(&scr);
        }
        let Some(key) = key else { continue };
        let n = v.in_tab(v.tab).len();
        v.status.clear();
        if v.typing && !key.starts_with("mouse:") {
            // Searching: the list filters as you type; arrows pick among the matches,
            // Enter opens the one selected, Ctrl+O opens it in Mirador (m is a letter of
            // the search here), Esc ends the search (the filter stays).
            let mut changed = false;
            match key.as_str() {
                "esc" => v.typing = false,
                "ctrl+o" => {
                    v.typing = false;
                    if v.sel < n {
                        let item = v.in_tab(v.tab)[v.sel].clone();
                        v.status = v.act(&item, true);
                    }
                }
                "enter" => {
                    v.typing = false;
                    if v.sel < n {
                        let item = v.in_tab(v.tab)[v.sel].clone();
                        v.status = "…".into();
                        v.render(&scr);
                        v.status = v.act(&item, false);
                        if !v.keep_open {
                            return Ok(());
                        }
                    }
                }
                "backspace" => {
                    v.query.pop();
                    changed = true;
                }
                "down" => v.sel = (v.sel + 1).min(n.saturating_sub(1)),
                "up" => v.sel = v.sel.saturating_sub(1),
                "pgdn" => v.sel = (v.sel + 10).min(n.saturating_sub(1)),
                "pgup" => v.sel = v.sel.saturating_sub(10),
                "right" | "\t" => (v.tab, v.sel, v.top, v.tab_chosen) = ((v.tab + 1) % TABS.len(), 0, 0, true),
                "left" | "backtab" => (v.tab, v.sel, v.top, v.tab_chosen) = ((v.tab + TABS.len() - 1) % TABS.len(), 0, 0, true),
                k if k.chars().count() == 1 && !k.chars().next().unwrap().is_control() => {
                    v.query.push_str(k);
                    changed = true;
                }
                _ => {}
            }
            if changed {
                v.sel = 0;
                v.top = 0;
                // Nothing here matches, but another tab has matches: go there.
                if v.in_tab(v.tab).is_empty() {
                    if let Some(i) = (0..TABS.len()).find(|&i| !v.in_tab(i).is_empty()) {
                        v.tab = i;
                    }
                }
            }
            dirty = true;
            continue;
        }
        if let Some(rest) = key.strip_prefix("mouse:") {
            let nums: Vec<usize> = rest.split(':').filter_map(|x| x.parse().ok()).collect();
            if let [button, mx, my] = nums[..] {
                if button == 64 {
                    v.sel = v.sel.saturating_sub(3);
                } else if button == 65 {
                    v.sel = (v.sel + 3).min(n.saturating_sub(1));
                } else if button == 0 && my == 3 {
                    if let Some(i) = v.tab_spans.iter().position(|(a, b)| *a <= mx && mx <= *b) {
                        (v.tab, v.sel, v.top, v.tab_chosen) = (i, 0, 0, true);
                    }
                } else if button == 0 {
                    if let Some(&(_, clicked)) = v.row_items.iter().find(|(y, _)| *y == my) {
                        if clicked == v.sel && v.sel < n {
                            let item = v.in_tab(v.tab)[v.sel].clone();
                            v.status = "…".into();
                            v.render(&scr);
                            v.status = v.act(&item, false);
                            if !v.keep_open {
                                return Ok(());
                            }
                        }
                        v.sel = clicked;
                    }
                }
            }
            dirty = true;
            continue;
        }
        match key.as_str() {
            "q" | "quit" => return Ok(()),
            "esc" if !v.keep_open => return Ok(()),
            "esc" => v.query.clear(),
            "right" | "l" | "\t" => (v.tab, v.sel, v.top, v.tab_chosen) = ((v.tab + 1) % TABS.len(), 0, 0, true),
            "left" | "h" | "backtab" => (v.tab, v.sel, v.top, v.tab_chosen) = ((v.tab + TABS.len() - 1) % TABS.len(), 0, 0, true),
            k @ ("1" | "2" | "3" | "4" | "5") => (v.tab, v.sel, v.top, v.tab_chosen) = (k.parse::<usize>().unwrap() - 1, 0, 0, true),
            "down" | "j" => v.sel = (v.sel + 1).min(n.saturating_sub(1)),
            "up" | "k" => v.sel = v.sel.saturating_sub(1),
            "pgdn" => v.sel = (v.sel + 10).min(n.saturating_sub(1)),
            "pgup" => v.sel = v.sel.saturating_sub(10),
            "/" => (v.typing, v.query, v.sel) = (true, String::new(), 0),
            "enter" if v.sel < n => {
                let item = v.in_tab(v.tab)[v.sel].clone();
                v.status = "…".into();
                v.render(&scr);
                v.status = v.act(&item, false);
                if !v.keep_open {
                    return Ok(());
                }
            }
            "m" | "ctrl+o" if v.sel < n => {
                let item = v.in_tab(v.tab)[v.sel].clone();
                v.status = v.act(&item, true);
            }
            _ => {}
        }
        dirty = true;
    }
}

/// `corral vars --json`: the variables of a console's session, for agents. With
/// `--lang`, that console's; without it, the console in view, like the variables pane
/// and `corral eval`, else the best match (pick_session).
fn print_json(lang: Option<&str>) -> Result<(), String> {
    let ws = env::current_workspace();
    let session = match lang {
        Some(l) => console::session(l, ws.as_deref()).ok().map(|(_, s)| s),
        None => {
            let in_view = env::active_lang(ws.as_deref(), &herdr::panes(ws.as_deref()).unwrap_or_default());
            console::session(&in_view, ws.as_deref()).ok().map(|(_, s)| s).or_else(console::pick_session)
        }
    };
    let Some(session) = session else {
        return Err(match lang {
            Some(l) => {
                let name = console::lang_name(l);
                trf!("there is no {name} session with Corral", "no hay una sesión de {name} con Corral")
            }
            None => tr("there is no R or Python session with Corral", "no hay una sesión de R ni de Python con Corral").to_string(),
        });
    };
    let dir = PathBuf::from(session.get("dir").str().unwrap_or(""));
    let data = std::fs::read_to_string(dir.join("vars.json")).ok().and_then(|t| crate::json::parse(&t).ok())
        .ok_or(tr("this session doesn't publish variables (is jsonlite missing?)", "esta sesión no publica variables (¿falta jsonlite?)"))?;
    // Restricted output (a sensitive session, or agent_output structure): no previews of
    // values, which can be the data itself; dimensions and signatures stay.
    // review counts too: these previews would reach the agent without the user seeing them.
    let rules = crate::profile::session_rules(&dir, &session);
    // agents off: no agent may touch the session, and this is how one would read it.
    if rules.access == "off" {
        eprintln!("{}", tr("corral: agents are off (corral config agents off), so corral vars --json lists nothing; corral config agents ask allows it",
                           "corral: los agentes están desactivados (corral config agents off), así que corral vars --json no lista nada; corral config agents ask lo permite"));
        std::process::exit(3);
    }
    let restricted = rules.sensitive || matches!(rules.output, "structure" | "review");
    let mut vars = data.get("vars").clone();
    // Whole paths are for Corral (crate::elsewhere); an agent gets the preview.
    if let Value::Arr(items) = &mut vars {
        items.iter_mut().for_each(|v| v.remove("path"));
    }
    if restricted {
        if let Value::Arr(items) = &mut vars {
            for v in items.iter_mut() {
                let keep = matches!(v.get("kind").str(), Some("data") | Some("function"));
                if !keep {
                    v.set("preview", Value::Null);
                }
            }
        }
    }
    let out = obj(vec![("session", session.get("id").clone()),
                       ("lang", session.get("lang").str().unwrap_or("r").into()),
                       ("console", session.get("pane_id").clone()),
                       ("restricted", restricted.into()),
                       ("vars", vars)]);
    print!("{}", out.to_json_pretty(1));
    Ok(())
}

/// The permanent variables pane under the R console, like Positron's Variables view.
pub fn split_pane() -> Result<String, String> {
    let ws = env::current_workspace();
    let console = console::find("r", ws.as_deref())
        .ok_or(tr("there is no corral:r console in this workspace", "no hay consola corral:r en este workspace"))?;
    if let Some(p) = herdr::labeled(&herdr::panes(ws.as_deref())?, "corral:vars") {
        let id = herdr::pane_id(p).to_string();
        env::notify("Variables", &trf!("already open in {id}", "ya está abierto en {id}"));
        return Ok(id);
    }
    split_under(&console, 0.62)
}

/// A variables pane under `pane`, which keeps `ratio` of the height.
pub fn split_under(pane: &str, ratio: f64) -> Result<String, String> {
    let new = herdr::split(pane, "down", Some(ratio), None)?;
    herdr::rename(&new, "corral:vars")?;
    herdr::start(&new, &format!("{} vars --pane", console::program()))?;
    Ok(new)
}

/// Open one of the plugin's popups. Retries while another modal is still closing.
/// Over herdr's socket, which only you can reach: what `env_vars` carry (a popup's text,
/// Mirador's address with its token) would be on the command line of herdr's CLI
/// (`--env KEY=VALUE`), where any user of the computer reads it (`ps`).
/// herdr says another popup is up by its code, ui_busy, which the error keeps after the
/// retries: a caller that waits its turn (eval's questions) looks for "busy" in it.
pub fn open_popup(entrypoint: &str, env_vars: &[(&str, &str)]) -> Result<(), String> {
    let mut last = String::new();
    for _ in 0..8 {
        match open_popup_once(entrypoint, env_vars) {
            Ok(()) => return Ok(()),
            Err(e) if e.to_lowercase().contains("busy") => {
                last = e;
                std::thread::sleep(Duration::from_millis(200));
            }
            Err(e) => return Err(e),
        }
    }
    Err(last)
}

/// open_popup, tried once: busy (another popup up) comes back at once, with "busy" in its
/// message, for a caller that has to look at something else before it tries again.
pub fn open_popup_once(entrypoint: &str, env_vars: &[(&str, &str)]) -> Result<(), String> {
    match herdr::call_coded("plugin.pane.open", popup_params(entrypoint, env_vars)) {
        Ok(_) => Ok(()),
        // busy() found "busy" in the code or the message, so the error says it either way.
        Err((code, msg)) if busy(&code, &msg) => Err(if code.is_empty() { msg } else { format!("{msg} ({code})") }),
        Err((_, msg)) => Err(msg),
    }
}

/// herdr didn't open a popup because another one is up (or still closing).
fn busy(code: &str, msg: &str) -> bool {
    code.to_lowercase().contains("busy") || msg.to_lowercase().contains("busy")
}

/// plugin.pane.open's parameters for one of the plugin's popups, as herdr's CLI sends
/// them for `herdr plugin pane open --plugin corral --entrypoint ENTRYPOINT --placement
/// popup --focus --env KEY=VALUE…`.
fn popup_params(entrypoint: &str, env_vars: &[(&str, &str)]) -> Value {
    let env = obj(env_vars.iter().map(|(k, v)| (*k, Value::from(*v))).collect());
    obj(vec![("plugin_id", "corral".into()), ("entrypoint", entrypoint.into()), ("placement", "popup".into()),
             ("focus", true.into()), ("env", env)])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json;

    /// A message's title and body show each control character as a space: the body may be
    /// a DuckDB error that names the file, and a file name can carry an escape sequence
    /// that would set the terminal's title or clear it.
    #[test]
    fn a_message_writes_no_control_characters() {
        let c = Colors::load();
        let body = "IO Error: No files found that match the pattern \"/tmp/a\x1b]0;owned\x07b\x1b[2J.parquet\"\nsecond\tline";
        let lines = message_lines("Couldn't\x07 open", body, &c);
        assert_eq!(lines.len(), 6, "{lines:?}");
        assert_eq!(lines[0], format!("{}{BOLD}Couldn't  open{RESET}", c.text));
        assert_eq!(lines[2], format!("{}IO Error: No files found that match the pattern \"/tmp/a ]0;owned b [2J.parquet\"{RESET}", c.muted));
        assert_eq!(lines[3], format!("{}second line{RESET}", c.muted));
    }

    /// A popup opens over herdr's socket with what herdr 0.9.5's CLI sends for `herdr
    /// plugin pane open --plugin corral --entrypoint problem --placement popup --focus
    /// --env …` (taken from its socket), the values as they are: an `=`, spaces, lines.
    #[test]
    fn a_popup_opens_over_the_socket_as_herdrs_cli_asks() {
        let params = popup_params("problem", &[("CORRAL_PROBLEM_TITLE", "No browser found"),
                                               ("CORRAL_PROBLEM_TEXT", "Open this address: http://127.0.0.1:7317/?token=a1b2&x=1\nthen Enter")]);
        assert_eq!(params.to_json(), r#"{"plugin_id":"corral","entrypoint":"problem","placement":"popup","focus":true,"env":{"CORRAL_PROBLEM_TITLE":"No browser found","CORRAL_PROBLEM_TEXT":"Open this address: http://127.0.0.1:7317/?token=a1b2&x=1\nthen Enter"}}"#);
        assert_eq!(popup_params("news", &[]).get("env"), &Value::obj());
    }

    /// The agent pane's border: the agent first (herdr shows the title in its place), then
    /// the profile, the console's language once its session is known, and the folder,
    /// under ~ when it is in your home.
    /// The script's border names the branch of the repository that holds its folder, as git
    /// finds it: a .git folder above, or the .git file of a worktree or submodule.
    #[test]
    fn the_script_border_names_the_git_branch() {
        assert_eq!(head_of("ref: refs/heads/main\n"), Some(Head::Branch("main".into())));
        assert_eq!(head_of("ref: refs/heads/fix/joins"), Some(Head::Branch("fix/joins".into())));
        assert_eq!(head_of("3f9a1c27e0b8d4c6a5f1e2d3c4b5a6978f0e1d2c\n"), Some(Head::Detached("3f9a1c2".into())));
        assert_eq!(head_of(""), None);
        assert_eq!(head_of("ref: "), None);
        assert_eq!(head_of("not a hash"), None);
        let es = crate::i18n::es();
        let (branch, detached) = if es { ("script · rama: main", "script · sin rama, en el commit 3f9a1c2") }
                                 else { ("script · branch: main", "script · no branch, at commit 3f9a1c2") };
        assert_eq!(script_title(&Head::Branch("main".into())), branch);
        assert_eq!(script_title(&Head::Detached("3f9a1c2".into())), detached);
        // A long name is cut where herdr cuts it, so the title compares with what it shows.
        assert_eq!(script_title(&Head::Branch("b".repeat(200))).chars().count(), TITLE_MAX);

        let root = std::env::temp_dir().join(format!("corral-test-git-head-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (repo, deep, outside) = (root.join("repo"), root.join("repo/analysis/2026"), root.join("plain"));
        for d in [&deep, &repo.join(".git"), &outside] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/analysis-2026\n").unwrap();
        assert_eq!(git_head(&repo), Some(Head::Branch("analysis-2026".into())));
        assert_eq!(git_head(&deep), Some(Head::Branch("analysis-2026".into())), "a folder inside the repository");
        assert_eq!(git_head(&outside), None, "no repository");
        // A worktree: its .git is a file naming its own folder in the main repository.
        let (tree, its_dir) = (root.join("tree"), repo.join(".git/worktrees/tree"));
        std::fs::create_dir_all(&tree).unwrap();
        std::fs::create_dir_all(&its_dir).unwrap();
        std::fs::write(its_dir.join("HEAD"), "ref: refs/heads/review\n").unwrap();
        std::fs::write(tree.join(".git"), format!("gitdir: {}\n", its_dir.display())).unwrap();
        assert_eq!(git_head(&tree), Some(Head::Branch("review".into())));
        // A submodule names it relative to itself.
        let sub = repo.join("analysis/lib");
        std::fs::create_dir_all(repo.join(".git/modules/lib")).unwrap();
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(repo.join(".git/modules/lib/HEAD"), "0123456789abcdef0123456789abcdef01234567\n").unwrap();
        std::fs::write(sub.join(".git"), "gitdir: ../../.git/modules/lib\n").unwrap();
        assert_eq!(git_head(&sub), Some(Head::Detached("0123456".into())));
        // Anything but a small file in HEAD's place is left unread: a huge file, and a
        // FIFO, whose read would wait for a writer that never comes.
        let odd = root.join("odd");
        std::fs::create_dir_all(odd.join(".git")).unwrap();
        std::fs::write(odd.join(".git/HEAD"), format!("ref: refs/heads/{}", "x".repeat(5000))).unwrap();
        assert_eq!(git_head(&odd), None, "a huge HEAD");
        std::fs::remove_file(odd.join(".git/HEAD")).unwrap();
        let made = std::process::Command::new("mkfifo").arg(odd.join(".git/HEAD")).status();
        assert!(made.is_ok_and(|st| st.success()), "mkfifo");
        assert_eq!(git_head(&odd), None, "a FIFO");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_border_names_agent_profile_language_and_folder() {
        let home = env::home().to_string_lossy().to_string();
        let profile = trf!("profile: {}", "perfil: {}", crate::profile::shown("balanced"));
        let meta = json::parse(&format!(r#"{{"id":"s1","lang":"r","r_version":"4.6.1","cwd":"{home}/work/onco"}}"#)).unwrap();
        assert_eq!(border_title(Some("claude"), None, "balanced", &meta, "/elsewhere"), format!("claude · {profile} · R 4.6.1 · ~/work/onco"));
        let py = json::parse(r#"{"id":"s2","lang":"python","python_version":"3.13.1","cwd":"/data/p"}"#).unwrap();
        assert_eq!(border_title(None, None, "balanced", &py, "/elsewhere"), format!("{profile} · Python 3.13.1 · /data/p"));
        // Before the console's session is known: the profile and the folder the pane is in.
        assert_eq!(border_title(Some("codex"), None, "balanced", &Value::obj(), "/data/q"), format!("codex · {profile} · /data/q"));
        // Only a folder in your home goes under ~: not one whose name starts the same.
        let beside = json::parse(&format!(r#"{{"id":"s3","lang":"r","r_version":"4.6.1","cwd":"{home}2/x"}}"#)).unwrap();
        assert!(border_title(None, None, "balanced", &beside, "/x").ends_with(&format!("{home}2/x")));
        let sensitive = trf!("profile: {}", "perfil: {}", crate::profile::shown("sensitive"));
        assert!(border_title(None, None, "sensitive", &meta, "/x").starts_with(&sensitive));
        // An agent that runs its shell commands without asking you: said right after its
        // name, which comes from what was found when herdr names none.
        let skips = tr("doesn't ask permission", "no pide permiso");
        assert_eq!(border_title(Some("claude"), Some(("claude", skips)), "balanced", &meta, "/x"), format!("claude · {skips} · {profile} · R 4.6.1 · ~/work/onco"));
        assert_eq!(border_title(None, Some(("gemini", skips)), "balanced", &Value::obj(), "/data/q"), format!("gemini · {skips} · {profile} · /data/q"));
        let auto = trf!("{} mode", "modo {}", "auto");
        assert_eq!(border_title(Some("claude"), Some(("claude", &auto)), "balanced", &Value::obj(), "/data/q"), format!("claude · {auto} · {profile} · /data/q"));
    }

    /// herdr's answers, as they come: a pane that is gone, an older herdr without titles
    /// (its answer for an unknown method), anything else to try again.
    #[test]
    fn herdrs_answers_read() {
        assert_eq!(report(&Ok(Value::obj())), Report::Done);
        assert_eq!(report(&Err("pane w1:p2 not found".into())), Report::Gone);
        assert_eq!(report(&Err("couldn't talk to herdr: Connection refused".into())), Report::Retry);
        let old = "invalid request: unknown variant `pane.report_metadata`, expected one of `ping`, `pane.list`";
        assert_eq!(report(&Err(old.into())), Report::Unsupported);
    }

    /// A stand-in for herdr: records each request, answers from `fail` (pane → error),
    /// and keeps the title each pane shows, as its pane list would give it.
    struct Fake {
        calls: Vec<String>,
        fail: std::collections::HashMap<String, String>,
        shows: std::collections::HashMap<String, String>,
    }

    impl Fake {
        fn new() -> Fake {
            Fake { calls: Vec::new(), fail: Default::default(), shows: Default::default() }
        }
        fn step(&mut self, b: &mut Border, want: Option<(&str, &str)>) -> bool {
            let want = want.map(|(p, t)| (p.to_string(), t.to_string()));
            let shown = want.as_ref().and_then(|(p, _)| self.shows.get(p)).cloned();
            let (calls, fail, shows) = (&mut self.calls, &self.fail, &mut self.shows);
            b.step(want.as_ref(), shown.as_deref(), &mut |pane, text| {
                calls.push(format!("{pane}={}", text.unwrap_or("-")));
                if let Some(e) = fail.get(pane) {
                    return Err(e.clone());
                }
                match text {
                    Some(t) => shows.insert(pane.to_string(), as_herdr_keeps(t)),
                    None => shows.remove(pane),
                };
                Ok(Value::obj())
            })
        }
        fn take(&mut self) -> Vec<String> {
            std::mem::take(&mut self.calls)
        }
    }

    /// The border's title moves with the details and the pane: set once, asked again until
    /// herdr takes it (the header keeps the details meanwhile), taken back from a pane that
    /// is no longer the target (again until herdr does), and set fresh when it returns.
    #[test]
    fn the_border_follows_its_target_whatever_herdr_answers() {
        let (mut b, mut h) = (Border::default(), Fake::new());
        assert!(h.step(&mut b, Some(("A", "balanced"))));
        assert_eq!(h.take(), ["A=balanced"]);
        assert!(h.step(&mut b, Some(("A", "balanced"))));
        assert!(h.take().is_empty(), "an unchanged title was asked for again");
        // A change herdr doesn't take: the header shows it until herdr does.
        h.fail.insert("A".into(), "busy".into());
        assert!(!h.step(&mut b, Some(("A", "sensitive"))));
        h.fail.clear();
        assert!(h.step(&mut b, Some(("A", "sensitive"))));
        assert_eq!(h.take(), ["A=sensitive", "A=sensitive"]);
        // The target moves to B, which herdr doesn't take yet: A is cleared, the header shows them.
        h.fail.insert("B".into(), "busy".into());
        assert!(!h.step(&mut b, Some(("B", "sensitive"))));
        assert_eq!(h.take(), ["A=-", "B=sensitive"]);
        // Back to A: set fresh, though A showed that text before; B's set, whose answer
        // didn't say it was taken, is taken back.
        h.fail.clear();
        assert!(h.step(&mut b, Some(("A", "sensitive"))));
        assert_eq!(h.take(), ["B=-", "A=sensitive"]);
        // No target: cleared; a clear herdr didn't take is asked again; a gone pane, not.
        h.fail.insert("A".into(), "busy".into());
        assert!(!h.step(&mut b, None));
        assert!(!h.step(&mut b, None));
        assert_eq!(h.take(), ["A=-", "A=-"]);
        h.fail.insert("A".into(), "pane A not found".into());
        assert!(!h.step(&mut b, None));
        assert!(!h.step(&mut b, None));
        assert_eq!(h.take(), ["A=-"]);
        assert!(b.all().is_empty());
        // A pane whose clear herdr didn't take becomes the target again: it is set, and
        // the pending clear is dropped, never taking back the title just set.
        h.fail.clear();
        assert!(h.step(&mut b, Some(("C", "x"))));
        h.fail.insert("C".into(), "busy".into());
        assert!(h.step(&mut b, Some(("D", "x"))), "D shows its title, whatever C's clear");
        h.fail.clear();
        assert!(h.step(&mut b, Some(("C", "x"))));
        assert!(h.step(&mut b, Some(("C", "x"))));
        assert_eq!(h.take(), ["C=x", "C=-", "D=x", "D=-", "C=x"]);
        assert_eq!(b.all(), ["C"]);
        // C's clear and its new title both refused, then no target: C is still taken back.
        h.fail.insert("C".into(), "busy".into());
        assert!(h.step(&mut b, Some(("E", "x"))));
        assert!(!h.step(&mut b, Some(("C", "y"))));
        assert!(b.all().contains(&"C".to_string()), "C was forgotten: {:?}", b.all());
        h.fail.clear();
        assert!(!h.step(&mut b, None));
        assert!(!h.shows.contains_key("C"), "C kept its old title");
        assert!(b.all().is_empty());
    }

    /// herdr stops showing the title it took (another variables pane cleared it): it is
    /// set again. Another source's title shown there isn't fought over, not even when the
    /// details change: the header keeps them.
    #[test]
    fn a_title_cleared_elsewhere_is_set_again() {
        let (mut b, mut h) = (Border::default(), Fake::new());
        assert!(h.step(&mut b, Some(("A", "x"))));
        h.shows.remove("A");
        assert!(h.step(&mut b, Some(("A", "x"))));
        assert_eq!(h.take(), ["A=x", "A=x"]);
        h.shows.insert("A".into(), "another source".into());
        assert!(!h.step(&mut b, Some(("A", "x"))));
        assert!(!h.step(&mut b, Some(("A", "x2"))));
        assert!(h.take().is_empty(), "it fought over the title");
    }

    /// A title whose answer was lost but that herdr shows is this pane's: later changes
    /// still replace it, unlike another source's.
    #[test]
    fn a_set_without_an_answer_that_arrived_is_known() {
        let (mut b, mut h) = (Border::default(), Fake::new());
        assert!(h.step(&mut b, Some(("A", "x"))));
        // y reaches herdr, but its answer is lost.
        h.fail.insert("A".into(), "couldn't talk to herdr: timed out".into());
        assert!(!h.step(&mut b, Some(("A", "y"))));
        h.shows.insert("A".into(), "y".into());
        h.fail.clear();
        assert!(h.step(&mut b, Some(("A", "y"))), "its own title was taken for another source's");
        assert!(h.step(&mut b, Some(("A", "z"))), "a later change didn't replace it");
        assert_eq!(h.take(), ["A=x", "A=y", "A=z"]);
        assert_eq!(b.all(), ["A"]);
    }

    /// A title set whose answer was lost may be on the pane: it is taken back when the
    /// target moves on.
    #[test]
    fn a_set_without_an_answer_is_taken_back() {
        let (mut b, mut h) = (Border::default(), Fake::new());
        h.fail.insert("A".into(), "couldn't talk to herdr: timed out".into());
        assert!(!h.step(&mut b, Some(("A", "x"))));
        assert_eq!(b.all(), ["A"]);
        h.fail.clear();
        assert!(!h.step(&mut b, None));
        assert_eq!(h.take(), ["A=x", "A=-"]);
        assert!(b.all().is_empty());
    }

    /// The title fits in what herdr keeps (80 characters), the folder shortened from its
    /// start; the one cached is the one herdr shows, so the border holds.
    #[test]
    fn the_title_fits_what_herdr_keeps() {
        let home = env::home().to_string_lossy().to_string();
        let long = json::parse(&format!(r#"{{"id":"s1","lang":"r","r_version":"4.6.1","cwd":"{home}/workspace/minsal/validacion-modelo-oncologico"}}"#)).unwrap();
        let t = border_title(Some("claude"), None, "balanced", &long, "/x");
        assert!(t.chars().count() <= TITLE_MAX, "{t}");
        assert!(t.ends_with("~/…/minsal/validacion-modelo-oncologico") || t.ends_with("…/validacion-modelo-oncologico"), "{t}");
        let deep = json::parse(r#"{"id":"s1","lang":"r","r_version":"4.6.1","cwd":"/data/projects/oncology/analysis/longitudinal-survival-models/run-2026"}"#).unwrap();
        let t = border_title(Some("claude"), None, "sensitive", &deep, "/x");
        assert!(t.chars().count() <= TITLE_MAX && t.ends_with("/run-2026"), "{t}");
        // One part longer than the room: its end.
        let one = format!("/{}", "a".repeat(100));
        assert_eq!(shorten(&one, 20).chars().count(), 20);
        assert!(shorten(&one, 20).starts_with('…'));
        assert_eq!(shorten("~/a/b", 80), "~/a/b");
        assert_eq!(as_herdr_keeps(&"x".repeat(81)).chars().count(), 80);
        assert_eq!(as_herdr_keeps("  tab\there  "), "tabhere");
        // A folder longer than a title keeps its last part: the project's name.
        let far = json::parse(&format!(r#"{{"id":"s1","lang":"r","r_version":"4.6.1","cwd":"/data/{}/distinct-project"}}"#, "a".repeat(80))).unwrap();
        let t = border_title(Some("claude"), None, "balanced", &far, "/x");
        assert!(t.ends_with("…/distinct-project") && t.chars().count() <= TITLE_MAX, "{t}");
        // Through a herdr that keeps 80 characters, the long title holds the border.
        let (mut b, mut h) = (Border::default(), Fake::new());
        let t = border_title(Some("claude"), None, "balanced", &long, "/x");
        assert!(h.step(&mut b, Some(("A", &t))));
        assert!(h.step(&mut b, Some(("A", &t))), "the header came back: herdr shows another string");
    }

    /// An older herdr without titles is asked once, and the details stay in the header.
    #[test]
    fn an_older_herdr_is_asked_once() {
        let (mut b, mut h) = (Border::default(), Fake::new());
        h.fail.insert("A".into(), "invalid request: unknown variant `pane.report_metadata`".into());
        assert!(!h.step(&mut b, Some(("A", "balanced"))));
        assert!(!h.step(&mut b, Some(("A", "sensitive"))));
        assert_eq!(h.take(), ["A=balanced"]);
    }
}
