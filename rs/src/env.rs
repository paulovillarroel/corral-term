//! Where Corral keeps things, what herdr tells a plugin action, and the small
//! helpers (time, quoting, processes, the clipboard) the rest of Corral shares.

use crate::herdr;
use crate::json::{self, Value};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

pub fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
}

fn xdg(var: &str, default: &str) -> PathBuf {
    match std::env::var_os(var) {
        Some(v) if !v.is_empty() => PathBuf::from(v),
        _ => home().join(default),
    }
}

pub fn state_dir() -> PathBuf {
    xdg("XDG_STATE_HOME", ".local/state").join("corral")
}

/// Make `dir` a folder only you can open (0700), creating it if needed. If
/// group or others could get in, everything already inside loses their access
/// too. The state folder holds what agents ran and what came back, your console
/// history and previews of your variables, so Corral keeps it this way.
pub fn make_private(dir: &Path) {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    if let Some(parent) = dir.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::DirBuilder::new().mode(0o700).create(dir);
    if std::fs::metadata(dir).is_ok_and(|m| m.permissions().mode() & 0o077 != 0) {
        close_up(dir);
    }
}

/// Take group's and others' access away from `path` and, for a folder, from
/// what it holds. Links are left as they are.
fn close_up(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let Ok(meta) = std::fs::symlink_metadata(path) else { return };
    if meta.file_type().is_symlink() {
        return;
    }
    let mode = meta.permissions().mode();
    if mode & 0o077 != 0 {
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode & !0o077));
    }
    if meta.is_dir() {
        for e in std::fs::read_dir(path).into_iter().flatten().flatten() {
            close_up(&e.path());
        }
    }
}

/// Keep the state folder yours only once it exists (see `make_private`). A
/// command that only prints its usage must not create it.
pub fn keep_state_private() {
    let dir = state_dir();
    if dir.is_dir() && !is_private(&dir) {
        close_up(&dir);
    }
}

/// Only you can open the folder (no access for group or others).
pub fn is_private(dir: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(dir).is_ok_and(|m| m.permissions().mode() & 0o077 == 0)
}

/// Open a file to add lines to, readable only by you when Corral creates it.
pub fn append_private(path: &Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new().create(true).append(true).mode(0o600).open(path)
}

/// Write a file only you can read (0600), whole: a temporary copy first, then
/// moved into place.
pub fn write_private(path: &Path, body: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let tmp = path.with_extension(format!("tmp-{}", random_hex(3)));
    let mut f = std::fs::OpenOptions::new().create(true).write(true).truncate(true).mode(0o600).open(&tmp)?;
    // A copy that couldn't be written or moved into place doesn't stay behind.
    let done = f.write_all(body).and_then(|_| std::fs::rename(&tmp, path));
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    done
}

/// A file in the state folder that Corral 0.1.7 and earlier kept under a Spanish
/// name (`old`): it moves to `name` the first time, so nothing is lost on upgrade.
pub fn state_file(name: &str, old: &str) -> PathBuf {
    let path = state_dir().join(name);
    let old = state_dir().join(old);
    if !path.exists() && old.exists() {
        let _ = std::fs::rename(&old, &path);
    }
    path
}

pub fn data_dir() -> PathBuf {
    xdg("XDG_DATA_HOME", ".local/share").join("corral")
}

/// Corral's settings. No file is no settings (a new installation). A file that is there
/// but can't be read as settings (cut short, broken, not an object, unreadable) gives none
/// either, marked UNREADABLE, so that everything deciding from this one read fails closed:
/// every agent request asks (eval::access_setting), the loosening check counts the rule
/// as ask, and an update leaves the file as it is (install::keep_approvals).
pub fn config() -> Value {
    match std::fs::read_to_string(xdg("XDG_CONFIG_HOME", ".config").join("corral/config.json")) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Value::obj(),
        Ok(text) => match json::parse(&text) {
            Ok(v @ Value::Obj(_)) => v,
            _ => json::obj(vec![(UNREADABLE, true.into())]),
        },
        Err(_) => json::obj(vec![(UNREADABLE, true.into())]),
    }
}

/// The mark config() leaves on settings it couldn't read; never written back.
pub const UNREADABLE: &str = "_unreadable";

pub fn config_unreadable(cfg: &Value) -> bool {
    cfg.get(UNREADABLE) == &Value::Bool(true)
}

/// The repository: CORRAL_REPO, else the folder this binary sits in
/// (<repo>/rs/target/release/corral, also in a downloaded release), else where
/// it was built from.
pub fn repo() -> PathBuf {
    static REPO: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    REPO.get_or_init(|| {
        if let Some(p) = std::env::var_os("CORRAL_REPO") {
            return PathBuf::from(p);
        }
        let is_repo = |d: &Path| d.join("rs/Cargo.toml").is_file() && d.join("herdr/herdr-plugin.toml").is_file();
        if let Ok(exe) = std::env::current_exe().and_then(|e| e.canonicalize()) {
            if let Some(d) = exe.ancestors().skip(1).find(|d| is_repo(d)) {
                return d.to_path_buf();
            }
        }
        Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap_or(Path::new(".")).to_path_buf()
    }).clone()
}

pub fn read_json(path: &Path) -> Value {
    std::fs::read_to_string(path).ok().and_then(|t| json::parse(&t).ok()).unwrap_or_else(Value::obj)
}

pub fn write_json(path: &Path, v: &Value) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(path, v.to_json());
}

pub fn plugin_context() -> Value {
    std::env::var("HERDR_PLUGIN_CONTEXT_JSON").ok().and_then(|t| json::parse(&t).ok()).unwrap_or(Value::Null)
}

pub fn current_workspace() -> Option<String> {
    if let Ok(ws) = std::env::var("HERDR_WORKSPACE_ID") {
        if !ws.is_empty() {
            return Some(ws);
        }
    }
    if let Some(ws) = plugin_context().get("workspace_id").str() {
        return Some(ws.to_string());
    }
    let list = herdr::call("workspace.list", Value::obj()).ok()?;
    list.get("workspaces").arr().iter().find(|w| w.get("focused") == &Value::Bool(true))
        .and_then(|w| w.get("workspace_id").str().map(String::from))
}

pub fn current_pane() -> Option<String> {
    for var in ["HERDR_PANE_ID"] {
        if let Ok(p) = std::env::var(var) {
            if !p.is_empty() {
                return Some(p);
            }
        }
    }
    if let Some(p) = plugin_context().get("focused_pane_id").str() {
        return Some(p.to_string());
    }
    std::env::var("HERDR_ACTIVE_PANE_ID").ok().filter(|p| !p.is_empty())
}

/// Live Corral sessions (R or Python), from their meta.json files.
pub fn sessions() -> Vec<Value> {
    let mut out = Vec::new();
    let Ok(dirs) = std::fs::read_dir(state_dir().join("sessions")) else { return out };
    for dir in dirs.flatten() {
        let mut meta = read_json(&dir.path().join("meta.json"));
        let Some(pid) = meta.get("pid").num() else { continue };
        if !pid_alive(pid as i64) {
            continue;
        }
        if meta.get("lang").is_null() {
            meta.set("lang", "r".into());
        }
        meta.set("dir", dir.path().to_string_lossy().to_string().into());
        out.push(meta);
    }
    out
}

/// Is the process running? A zombie (ended, not yet collected) counts as ended.
/// Checkpoint folders whose console has ended, closed or not, removed: how many, and
/// what couldn't be (folder or listing, with why), so nobody is told they are gone when
/// they aren't. Each is named after its console's pid (r-PANE-PID, py-PANE-PID); a
/// running console's is left to that console, which deletes it at its next command when
/// checkpoints are off. No folder at all is nothing to remove.
pub fn remove_ended_checkpoints(dir: &Path) -> (usize, Vec<String>) {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (0, Vec::new()),
        Err(e) => return (0, vec![format!("{}: {e}", dir.display())]),
    };
    let (mut removed, mut failed) = (0, Vec::new());
    for e in entries {
        let e = match e {
            Ok(e) => e,
            Err(err) => {
                failed.push(format!("{}: {err}", dir.display()));
                continue;
            }
        };
        if !e.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let name = e.file_name().to_string_lossy().into_owned();
        let pid = name.rsplit('-').next().and_then(|p| p.parse::<i64>().ok());
        if !(e.path().join("closed").exists() || !pid.is_some_and(pid_alive)) {
            continue;
        }
        match std::fs::remove_dir_all(e.path()) {
            Ok(()) => removed += 1,
            Err(err) => failed.push(format!("{}: {err}", e.path().display())),
        }
    }
    (removed, failed)
}

pub use crate::os::pid_alive;

/// Folders of sessions whose R or Python has ended go away, with the previews of
/// variables and the agents' requests they held. A folder without meta.json
/// waits a day: its console may be starting right now.
pub fn remove_dead_sessions() {
    let Ok(dirs) = std::fs::read_dir(state_dir().join("sessions")) else { return };
    for dir in dirs.flatten().map(|e| e.path()).filter(|p| p.is_dir()) {
        let dead = match read_json(&dir.join("meta.json")).get("pid").num() {
            Some(pid) => !pid_alive(pid as i64),
            None => dir.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|a| a.as_secs() > 86400),
        };
        if dead {
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}

/// A session closed on purpose: its checkpoint goes, and a marker tells a copy
/// still writing (and the next console) not to bring it back.
pub fn close_checkpoint(session: &Value) {
    let Some(id) = session.get("id").str() else { return };
    let prefix = if session.get("lang").str() == Some("python") { "py" } else { "r" };
    let dir = state_dir().join("checkpoints").join(format!("{prefix}-{id}"));
    let _ = std::fs::remove_dir_all(&dir);
    if std::fs::create_dir_all(&dir).is_ok() {
        let _ = std::fs::write(dir.join("closed"), "");
    }
}

/// A log that grew past 5 MB starts over, so logs don't fill the disk.
pub fn trim_log(path: &Path) {
    if std::fs::metadata(path).is_ok_and(|m| m.len() > 5 * 1024 * 1024) {
        let _ = std::fs::remove_file(path);
    }
}

pub fn session_for(pane: &str) -> Option<Value> {
    sessions().into_iter().find(|s| s.get("pane_id").str() == Some(pane))
}

/// The layout state of all workspaces (the active console, what ctrl+b t hid).
pub fn layout_file() -> PathBuf {
    state_file("layout.json", "expandido.json")
}

pub fn ws_key(ws: Option<&str>) -> String {
    ws.unwrap_or("default").to_string()
}

/// The language the layout's console spot last had, as the layout's state keeps it.
pub fn saved_lang(ws: Option<&str>) -> Option<String> {
    read_json(&layout_file()).get(&ws_key(ws)).get("active").str().map(String::from)
}

/// The language of the console in the layout's console spot: R unless you switched.
pub fn active_lang(ws: Option<&str>, panes: &[Value]) -> String {
    let lang = saved_lang(ws).unwrap_or_else(|| "r".into());
    if lang != "r" && herdr::labeled(panes, &format!("corral:{lang}")).is_none() {
        return "r".into();
    }
    lang
}

/// The agents Corral knows: the command, and the name people know it by. With no
/// `corral config agent`, the agent pane runs the first one installed. Antigravity comes
/// before Gemini CLI, which Google no longer lets personal accounts use: with both
/// installed, the one that starts opens.
pub const AGENTS: &[(&str, &str)] = &[("claude", "Claude Code"), ("codex", "Codex"), ("agy", "Antigravity"), ("gemini", "Gemini CLI"), ("opencode", "opencode")];

/// Their names, for the messages that say which ones Corral looks for.
pub fn known_agents() -> String {
    AGENTS.iter().map(|(_, name)| *name).collect::<Vec<_>>().join(", ")
}

/// The first agent in AGENTS that `installed` finds.
pub fn first_agent(installed: impl Fn(&str) -> bool) -> Option<&'static str> {
    AGENTS.iter().map(|(cmd, _)| *cmd).find(|cmd| installed(cmd))
}

/// A command's words as a POSIX shell splits them, without running or expanding anything:
/// single quotes keep what they hold, double quotes all but the backslash before `"`, `\`,
/// `$` and `` ` ``, and a backslash outside quotes the character after it. How `corral
/// config agent` reads once the layout types it into the agent pane's shell.
pub fn shell_words(line: &str) -> Vec<String> {
    let (mut words, mut word, mut started) = (Vec::new(), String::new(), false);
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                started = true;
                word.extend(chars.by_ref().take_while(|c| *c != '\''));
            }
            '"' => {
                started = true;
                while let Some(c) = chars.next() {
                    match c {
                        '"' => break,
                        '\\' if matches!(chars.peek(), Some('"' | '\\' | '$' | '`')) => word.extend(chars.next()),
                        c => word.push(c),
                    }
                }
            }
            '\\' => {
                started = true;
                word.extend(chars.next().filter(|n| *n != '\n'));
            }
            c if c.is_whitespace() => {
                if started {
                    words.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            c => {
                started = true;
                word.push(c);
            }
        }
    }
    if started {
        words.push(word);
    }
    words
}

/// A shell word that sets a variable for the command after it: NAME=value.
pub fn is_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        name.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_') && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

/// Whether a word, as shell_words gives it, holds what only a shell expands: a variable
/// or a command ($HOME, $(…), `…`), or ~ for a home folder (at its start, or after = or :).
pub fn expands(word: &str) -> bool {
    word.contains(['$', '`']) || word.starts_with('~') || word.contains("=~") || word.contains(":~")
}

/// An agent's name, for a command Corral knows; the command itself otherwise.
pub fn agent_name(command: &str) -> String {
    let cmd = command.split_whitespace().next().unwrap_or("");
    AGENTS.iter().find(|(c, _)| *c == cmd).map(|(_, n)| n.to_string()).unwrap_or_else(|| cmd.to_string())
}

/// Corral's own tested copy of a program it downloads (Fresh, DuckDB, Air), by a path
/// that stays the same across versions: the installer points tools/bin/NAME at the version
/// this Corral was tested with. Corral runs that one, as it runs its own Ark, so a version
/// you install yourself, or update outside Corral, doesn't change what Corral runs.
pub fn corral_tool(name: &str) -> PathBuf {
    data_dir().join("tools/bin").join(name)
}

/// The program Corral runs: its own copy when it's there, else the one on the PATH (an
/// installation whose download failed), else the bare name.
pub fn tool(name: &str) -> PathBuf {
    let own = corral_tool(name);
    if own.is_file() { own } else { which(name).unwrap_or_else(|| PathBuf::from(name)) }
}

/// Whether there is one to run.
pub fn has_tool(name: &str) -> bool {
    corral_tool(name).is_file() || which(name).is_some()
}

/// The first program by that name on the PATH that isn't Corral's own copy or a link to
/// it: yours, which Corral leaves to you.
pub fn which_yours(name: &str) -> Option<PathBuf> {
    which_yours_in(name, &std::env::var_os("PATH")?, &data_dir().join("tools"))
}

fn which_yours_in(name: &str, path: &std::ffi::OsStr, tools: &Path) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let tools = std::fs::canonicalize(tools).ok();
    // A program, as the shell finds one: a file it may run (a file that isn't runnable
    // earlier on the PATH doesn't hide a later one).
    let runnable = |p: &Path| std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0);
    std::env::split_paths(path).map(|d| d.join(name)).filter(|p| runnable(p))
        .find(|p| !tools.as_ref().is_some_and(|t| std::fs::canonicalize(p).is_ok_and(|r| r.starts_with(t))))
}

/// tool() as a word for a shell command line.
pub fn tool_command(name: &str) -> String {
    sh_quote(&tool(name).to_string_lossy())
}

pub fn which(cmd: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|d| d.join(cmd)).find(|p| p.is_file())
}

/// True when a command's arguments ask for its usage (`-h` or `--help`): the
/// command prints it and stops before it touches herdr or any state.
pub fn wants_help(args: &[String]) -> bool {
    args.iter().any(|a| a == "-h" || a == "--help")
}

/// A notice: on stderr, and inside herdr as its notification too. herdr 0.9.5 ships its
/// toasts off (ui.toast.delivery = "off"), so a notice that says something went wrong
/// goes through problem::show, which a plugin action shows in a popup.
pub fn notify(title: &str, body: &str) {
    if body.is_empty() {
        eprintln!("corral: {title}");
    } else {
        eprintln!("corral: {title}: {body}");
    }
    toast(title, body);
}

/// herdr's notification only (a toast, when the user turned them on), inside herdr.
pub fn toast(title: &str, body: &str) {
    if std::env::var("HERDR_ENV").as_deref() == Ok("1") {
        let body = if body.is_empty() { " " } else { body };
        let _ = herdr::call("notification.show", json::obj(vec![("title", title.into()), ("body", body.into())]));
    }
}

/// Random bytes for a secret (Ark's key, Mirador's token), as hex, from the system's
/// random source and nothing else: without it, no key rather than a guessable one.
pub fn secret_hex(bytes: usize) -> Result<String, String> {
    use std::io::Read;
    let mut buf = vec![0u8; bytes];
    std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut buf))
        .map_err(|e| trf!("couldn't read /dev/urandom for a key: {e}", "no pude leer /dev/urandom para una clave: {e}"))?;
    Ok(buf.iter().map(|b| format!("{b:02x}")).collect())
}

/// Random hex for names (files, ids), which only need to differ: from the system's
/// random source, or the clock if that can't be read.
pub fn random_hex(bytes: usize) -> String {
    use std::io::Read;
    let mut buf = vec![0u8; bytes];
    if std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut buf)).is_err() {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        buf = t.as_nanos().to_le_bytes()[..bytes.min(16)].to_vec();
    }
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

/// Files in `dir` matching the extension, older than `seconds`, go away.
pub fn remove_old(dir: &Path, ext: &str, seconds: u64) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let p = e.path();
        if p.extension().and_then(|x| x.to_str()) != Some(ext) {
            continue;
        }
        let old = e.metadata().and_then(|m| m.modified()).ok()
            .and_then(|t| t.elapsed().ok()).map(|d| d.as_secs() > seconds).unwrap_or(false);
        if old {
            let _ = std::fs::remove_file(p);
        }
    }
}

pub fn in_herdr() -> bool {
    std::env::var("HERDR_ENV").as_deref() == Ok("1")
}

/// Windows programs started from WSL go through the interop socket in
/// WSL_INTEROP. The herdr server keeps the socket of the terminal that started
/// it, which goes away when that terminal closes: use one that is still alive.
pub fn windows_env(cmd: &mut Command) {
    if std::env::var_os("WSL_INTEROP").map(|p| Path::new(&p).exists()).unwrap_or(false) {
        return;
    }
    let mut found: Vec<PathBuf> = std::fs::read_dir("/run/WSL").map(|d| {
        d.flatten().map(|e| e.path()).filter(|p| p.to_string_lossy().ends_with("_interop")).collect()
    }).unwrap_or_default();
    found.sort_by_key(|p| std::cmp::Reverse(p.metadata().and_then(|m| m.modified()).ok()));
    let first = Path::new("/run/WSL/1_interop");
    if let Some(p) = std::iter::once(first.to_path_buf()).chain(found).find(|p| p.exists()) {
        cmd.env("WSL_INTEROP", p);
    }
}

/// The text in the system clipboard (CORRAL_CLIPBOARD, macOS, Wayland, X11, or Windows
/// from WSL). Only text: an image there (a screenshot) counts as nothing.
pub fn read_clipboard() -> String {
    let mut candidates: Vec<Vec<String>> = Vec::new();
    if let Ok(custom) = std::env::var("CORRAL_CLIPBOARD") {
        candidates.push(vec!["sh".into(), "-c".into(), custom]);
    }
    if cfg!(target_os = "macos") {
        candidates.push(vec!["pbpaste".into()]);
    }
    if std::env::var_os("WAYLAND_DISPLAY").is_some() && which("wl-paste").is_some() {
        candidates.push(vec!["wl-paste".into(), "--no-newline".into(), "--type".into(), "text".into()]);
    }
    if std::env::var_os("DISPLAY").is_some() && which("xclip").is_some() {
        candidates.push(vec!["xclip".into(), "-o".into(), "-selection".into(), "clipboard".into(), "-t".into(), "UTF8_STRING".into()]);
    }
    if std::env::var_os("WSL_DISTRO_NAME").is_some() && which("powershell.exe").is_some() {
        // Slow (about 2 s): the last resort.
        candidates.push(["powershell.exe", "-NoProfile", "-NonInteractive", "-Command",
                         "[Console]::OutputEncoding=[Text.Encoding]::UTF8; Get-Clipboard -Raw"]
                        .iter().map(|s| s.to_string()).collect());
    }
    for argv in candidates {
        let Some((prog, rest)) = argv.split_first() else { continue };
        let mut cmd = Command::new(prog);
        cmd.args(rest).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        if prog.ends_with(".exe") {
            cmd.current_dir("/mnt/c");
            windows_env(&mut cmd);
        }
        if let Ok(out) = cmd.output() {
            let Ok(text) = String::from_utf8(out.stdout) else { continue };
            let text = text.replace("\r\n", "\n");
            if out.status.success() && !text.trim().is_empty() && !text.contains('\0') {
                return text;
            }
        }
    }
    String::new()
}

#[repr(C)]
struct Tm {
    sec: i32,
    min: i32,
    hour: i32,
    mday: i32,
    mon: i32,
    year: i32,
    wday: i32,
    yday: i32,
    isdst: i32,
    gmtoff: i64,
    zone: *const u8,
}

extern "C" {
    fn localtime_r(t: *const i64, out: *mut Tm) -> *mut Tm;
    fn access(path: *const std::ffi::c_char, mode: i32) -> i32;
}

/// Can this user write in `path` (like Python's os.access(path, os.W_OK))?
pub fn writable(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(c) = std::ffi::CString::new(path.as_os_str().as_bytes()) else { return false };
    // SAFETY: a valid NUL-terminated path; access only reads it.
    unsafe { access(c.as_ptr(), 2) == 0 }
}

/// Local date and time as (year, month, day, hour, minute, second).
pub fn local_now() -> (i32, i32, i32, i32, i32, i32) {
    local_at(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0))
}

/// As local_now, for `now` seconds since 1970.
pub fn local_at(now: i64) -> (i32, i32, i32, i32, i32, i32) {
    let mut tm = Tm { sec: 0, min: 0, hour: 0, mday: 0, mon: 0, year: 0, wday: 0, yday: 0, isdst: 0, gmtoff: 0, zone: std::ptr::null() };
    // SAFETY: localtime_r only writes into the struct we pass.
    unsafe { localtime_r(&now, &mut tm) };
    (tm.year + 1900, tm.mon + 1, tm.mday, tm.hour, tm.min, tm.sec)
}

/// "20261122-013040": for file and folder names.
pub fn stamp() -> String {
    let (y, mo, d, h, mi, s) = local_now();
    format!("{y:04}{mo:02}{d:02}-{h:02}{mi:02}{s:02}")
}

/// The command that installs a system package here, for you to run (Corral never runs
/// sudo): Homebrew on macOS, with where to get it when it isn't there; apt, dnf, pacman or
/// zypper on Linux and WSL.
pub fn install_command(pkg: &str) -> String {
    if cfg!(target_os = "macos") {
        return if which("brew").is_some() { format!("brew install {pkg}") } else { format!("brew install {pkg}   (Homebrew: https://brew.sh)") };
    }
    for (tool, cmd) in [("apt-get", "sudo apt install"), ("dnf", "sudo dnf install"), ("pacman", "sudo pacman -S"), ("zypper", "sudo zypper install")] {
        if which(tool).is_some() {
            return format!("{cmd} {pkg}");
        }
    }
    trf!("{pkg}, with your system's package manager", "{pkg}, con el gestor de paquetes de tu sistema")
}

/// Quote a word for a shell command line, like Python's shlex.quote.
pub fn sh_quote(s: &str) -> String {
    if !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "@%+=:,./_-".contains(c)) {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\"'\"'"))
    }
}

/// Command lines of this user's running processes (an editor shows the file it has open).
pub fn command_lines() -> Vec<String> {
    crate::os::pids().into_iter().filter_map(crate::os::args).map(|a| a.join(" ")).collect()
}

extern "C" {
    fn setsid() -> i32;
}

/// Start a program on its own, in a new session: it outlives this process and
/// the pane or popup it came from. Output goes to `log`, or nowhere.
pub fn spawn_detached(cmd: &mut Command, log: Option<&Path>) -> std::io::Result<()> {
    use std::process::Stdio;
    cmd.stdin(Stdio::null());
    match log.and_then(|l| append_private(l).ok()) {
        Some(f) => {
            let f2 = f.try_clone()?;
            cmd.stdout(f).stderr(f2);
        }
        None => {
            cmd.stdout(Stdio::null()).stderr(Stdio::null());
        }
    }
    // SAFETY: setsid() is async-signal-safe and touches nothing of the parent.
    unsafe {
        cmd.pre_exec(|| {
            setsid();
            Ok(())
        });
    }
    cmd.spawn().map(|_| ())
}

/// spawn_detached, for a program that has to outlive whoever started this one: it also has
/// no parent here, so a tool that kills an agent's command and everything under it doesn't
/// reach it, SIGKILL included. Its standard input is the pipe returned, which closes when
/// this process ends, however it does.
pub fn spawn_apart(cmd: &mut Command) -> std::io::Result<std::process::ChildStdin> {
    use std::process::Stdio;
    extern "C" {
        fn fork() -> i32;
        fn _exit(code: i32) -> !;
    }
    cmd.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null());
    // SAFETY: setsid(), fork() and _exit() are async-signal-safe, and nothing else runs
    // between this fork and the program's exec. The process in between ends at once.
    unsafe {
        cmd.pre_exec(|| {
            setsid();
            match fork() {
                -1 => Err(std::io::Error::last_os_error()),
                0 => Ok(()),
                _ => _exit(0),
            }
        });
    }
    let mut between = cmd.spawn()?;
    let stdin = between.stdin.take();
    let _ = between.wait();
    stdin.ok_or_else(|| std::io::Error::other("no pipe to the program"))
}

/// spawn_detached, with `input` on the program's standard input (written whole, then
/// closed) and its output nowhere. This process doesn't wait for it: a thread collects its
/// exit while this process lasts, and the system after.
pub fn spawn_detached_with_input(cmd: &mut Command, input: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::process::Stdio;
    cmd.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null());
    // SAFETY: as in spawn_detached.
    unsafe {
        cmd.pre_exec(|| {
            setsid();
            Ok(())
        });
    }
    let mut child = cmd.spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(input);
    }
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

extern "C" {
    #[link_name = "kill"]
    fn c_kill(pid: i32, sig: i32) -> i32;
}

/// Send a signal to a process. True if it was delivered.
pub fn kill(pid: i32, sig: i32) -> bool {
    pid > 0 && unsafe { c_kill(pid, sig) == 0 }
}

/// Send a signal to a whole process group (a job, like a console and its children).
pub fn kill_group(pgid: i32, sig: i32) -> bool {
    pgid > 1 && unsafe { c_kill(-pgid, sig) == 0 }
}

/// Split a command line into words like a shell (quotes and backslashes), like Python's shlex.split.
pub fn sh_split(s: &str) -> Vec<String> {
    let (mut words, mut cur, mut has) = (Vec::new(), String::new(), false);
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                has = true;
                for d in chars.by_ref() {
                    if d == '\'' { break; }
                    cur.push(d);
                }
            }
            '"' => {
                has = true;
                while let Some(d) = chars.next() {
                    match d {
                        '"' => break,
                        '\\' => if let Some(e) = chars.next() { cur.push(e) },
                        _ => cur.push(d),
                    }
                }
            }
            '\\' => if let Some(e) = chars.next() { cur.push(e); has = true },
            c if c.is_whitespace() => {
                if has || !cur.is_empty() {
                    words.push(std::mem::take(&mut cur));
                    has = false;
                }
            }
            c => cur.push(c),
        }
    }
    if has || !cur.is_empty() {
        words.push(cur);
    }
    words
}

#[cfg(test)]
mod tests {

    /// Yours is the first on the PATH that isn't Corral's copy, even when Corral's link to
    /// its copy comes first.
    #[test]
    fn your_copy_is_found_past_corrals() {
        let root = std::env::temp_dir().join(format!("corral-test-yours-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (tools, first, later) = (root.join("tools"), root.join("first"), root.join("later"));
        for d in [&tools.join("fresh-0.5.9"), &first, &later] {
            std::fs::create_dir_all(d).unwrap();
        }
        let runnable = |p: &Path| {
            use std::os::unix::fs::PermissionsExt;
            std::fs::write(p, "").unwrap();
            std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        // Corral's copy is runnable too: it's skipped for being Corral's, not for its mode.
        runnable(&tools.join("fresh-0.5.9/fresh"));
        std::os::unix::fs::symlink(tools.join("fresh-0.5.9/fresh"), first.join("fresh")).unwrap();
        let path = std::env::join_paths([&first, &later]).unwrap();
        assert_eq!(which_yours_in("fresh", &path, &tools), None, "only Corral's");
        runnable(&later.join("fresh"));
        assert_eq!(which_yours_in("fresh", &path, &tools), Some(later.join("fresh")));
        // A file that isn't runnable earlier on the PATH doesn't hide yours.
        let middle = root.join("middle");
        std::fs::create_dir_all(&middle).unwrap();
        std::fs::write(middle.join("fresh"), "notes").unwrap();
        let path = std::env::join_paths([&first, &middle, &later]).unwrap();
        assert_eq!(which_yours_in("fresh", &path, &tools), Some(later.join("fresh")));
        let _ = std::fs::remove_dir_all(&root);
    }
    use super::*;

    #[test]
    fn checkpoints_of_ended_consoles_go_running_ones_stay() {
        let dir = std::env::temp_dir().join(format!("corral-checkpoints-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let me = std::process::id();
        for name in [format!("r-w1-p2-{me}"), format!("py-w1-p3-{me}"), "r-w1-p4-999999999".into(), "py-pid-999999998".into()] {
            std::fs::create_dir_all(dir.join(&name)).unwrap();
        }
        std::fs::write(dir.join(format!("py-w1-p3-{me}")).join("closed"), "").unwrap(); // closed on purpose
        std::fs::write(dir.join("notes.txt"), "").unwrap(); // not a folder: left alone
        assert_eq!(remove_ended_checkpoints(&dir), (3, vec![]));
        assert!(dir.join(format!("r-w1-p2-{me}")).is_dir(), "a running console's copy stays");
        assert!(!dir.join(format!("py-w1-p3-{me}")).exists() && !dir.join("r-w1-p4-999999999").exists() && !dir.join("py-pid-999999998").exists());
        assert!(dir.join("notes.txt").exists());
        assert_eq!(remove_ended_checkpoints(&dir.join("missing")), (0, vec![]));
        // One that can't be removed is reported, not counted.
        use std::os::unix::fs::PermissionsExt;
        let stuck = dir.join("r-w1-p5-999999997");
        std::fs::create_dir_all(stuck.join("plots")).unwrap();
        std::fs::write(stuck.join("plots/1.png"), "").unwrap();
        std::fs::set_permissions(stuck.join("plots"), std::fs::Permissions::from_mode(0o500)).unwrap();
        let (removed, failed) = remove_ended_checkpoints(&dir);
        std::fs::set_permissions(stuck.join("plots"), std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(removed, 0);
        assert!(failed.len() == 1 && failed[0].contains("r-w1-p5-999999997"), "{failed:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn secrets_come_from_the_random_source() {
        let (a, b) = (secret_hex(16).unwrap(), secret_hex(16).unwrap());
        assert_eq!(a.len(), 32);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }

    #[test]
    fn the_first_agent_installed() {
        assert_eq!(first_agent(|c| c == "opencode"), Some("opencode"));
        assert_eq!(first_agent(|c| c == "codex" || c == "opencode"), Some("codex"));
        assert_eq!(first_agent(|c| c == "gemini" || c == "agy"), Some("agy"));
        assert_eq!(known_agents(), "Claude Code, Codex, Antigravity, Gemini CLI, opencode");
        assert_eq!(first_agent(|_| true), Some("claude"));
        assert_eq!(first_agent(|_| false), None);
        assert_eq!(agent_name("opencode"), "opencode");
        assert_eq!(agent_name("gemini --yolo"), "Gemini CLI");
        assert_eq!(agent_name("aider --model x"), "aider");
    }

    /// `corral config agent` as the agent pane's shell reads it: quoted or not, the same words.
    #[test]
    fn a_command_split_as_the_shell_does() {
        let w = |line: &str| shell_words(line);
        for line in ["claude --permission-mode bypassPermissions", "claude --permission-mode 'bypassPermissions'",
                     "claude --permission-mode \"bypassPermissions\"", "claude --permission-mode bypass\\Permissions",
                     "  claude   --permission-mode 'bypass'\"Permissions\"  "] {
            assert_eq!(w(line), ["claude", "--permission-mode", "bypassPermissions"], "{line}");
        }
        assert_eq!(w(r#"a 'b c' "d \"e\" $f \x" g\ h '' """#), ["a", "b c", "d \"e\" $f \\x", "g h", "", ""]);
        assert_eq!(w(""), Vec::<String>::new());
        assert!(is_assignment("CLAUDE_CONFIG_DIR=/x") && is_assignment("_A1=") && !is_assignment("--mode=x") && !is_assignment("1A=x") && !is_assignment("claude"));
        // What only the shell expands, which Corral leaves as written.
        for word in w(r#"CLAUDE_CONFIG_DIR="$HOME/x" A=`pwd` B=$(pwd) C=~/x ~/s.json PATH=/a:~/b ${X}"#) {
            assert!(expands(&word), "{word}");
        }
        for word in w("CLAUDE_CONFIG_DIR=/home/u/x claude --settings s.json a~b --permission-mode plan") {
            assert!(!expands(&word), "{word}");
        }
    }
}
