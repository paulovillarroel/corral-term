//! herdr's socket API: one newline-terminated JSON request, one JSON reply.
//! Talking to the socket directly avoids starting the herdr CLI for every call.

use crate::i18n::tr;
use crate::json::{self, obj, Value};
use std::ffi::OsString;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

/// The socket of the herdr this process talks to: the one whose pane it runs in, or your
/// default one outside herdr.
pub fn socket_path() -> PathBuf {
    socket_of(&[], |k| std::env::var_os(k))
}

/// The socket of the herdr that a process with these arguments and variables talks to, by
/// herdr's own rules (as `herdr status server` of 0.9.5 answers): --session, then
/// HERDR_SOCKET_PATH, then HERDR_SESSION, else the default session.
pub fn socket_of(args: &[String], var: impl Fn(&str) -> Option<OsString>) -> PathBuf {
    let var = |k: &str| var(k).filter(|v| !v.is_empty());
    let asked = args.iter().enumerate().find_map(|(i, a)| match a.strip_prefix("--session")? {
        "" => args.get(i + 1).map(OsString::from),
        rest => rest.strip_prefix('=').map(OsString::from),
    });
    if asked.is_none() {
        if let Some(p) = var("HERDR_SOCKET_PATH") {
            return PathBuf::from(p);
        }
    }
    let folder = var("XDG_CONFIG_HOME").map(PathBuf::from)
        .unwrap_or_else(|| var("HOME").map(PathBuf::from).unwrap_or_else(crate::env::home).join(".config")).join("herdr");
    match asked.or_else(|| var("HERDR_SESSION")) {
        Some(name) if name != "default" => folder.join("sessions").join(name).join("herdr.sock"),
        _ => folder.join("herdr.sock"),
    }
}

pub fn call(method: &str, params: Value) -> Result<Value, String> {
    call_coded(method, params).map_err(|(_, msg)| msg)
}

/// call, with herdr's code for what it refused apart from the message: Err((code,
/// message)), as ("ui_busy", "a popup pane is already open") while another popup is up.
/// The code is empty when herdr gave none, or wasn't reached.
pub fn call_coded(method: &str, params: Value) -> Result<Value, (String, String)> {
    let plain = |e: String| (String::new(), e);
    let mut sock = UnixStream::connect(socket_path()).map_err(|e| plain(trf!("couldn't talk to herdr: {e}", "no pude hablar con herdr: {e}")))?;
    sock.set_read_timeout(Some(Duration::from_secs(5))).ok();
    sock.set_write_timeout(Some(Duration::from_secs(5))).ok();
    let request = obj(vec![("id", "corral".into()), ("method", method.into()), ("params", params)]);
    sock.write_all(format!("{}\n", request.to_json()).as_bytes()).map_err(|e| plain(e.to_string()))?;
    let mut line = String::new();
    BufReader::new(&sock).read_line(&mut line).map_err(|e| plain(e.to_string()))?;
    reply(&line)
}

/// herdr's reply line: its result, or the code and message of its error.
fn reply(line: &str) -> Result<Value, (String, String)> {
    let reply = json::parse(line.trim()).map_err(|e| (String::new(), e))?;
    let error = reply.get("error");
    if !error.is_null() {
        let msg = error.get("message").str().unwrap_or_else(|| tr("herdr failed", "herdr falló"));
        return Err((error.get("code").str().unwrap_or("").to_string(), msg.to_string()));
    }
    Ok(reply.get("result").clone())
}

pub fn panes(workspace: Option<&str>) -> Result<Vec<Value>, String> {
    let params = obj(vec![("workspace_id", workspace.map(Value::from).unwrap_or(Value::Null))]);
    Ok(call("pane.list", params)?.get("panes").arr().to_vec())
}

/// Whether `workspace` is the one in view, as herdr says; None when it can't say (herdr
/// not reached, a workspace that's gone).
pub fn workspace_focused(workspace: &str) -> Option<bool> {
    let got = call("workspace.get", obj(vec![("workspace_id", workspace.into())])).ok()?;
    match got.get("workspace").get("focused") {
        Value::Bool(b) => Some(*b),
        _ => None,
    }
}

pub fn tabs(workspace: &str) -> Result<Vec<Value>, String> {
    Ok(call("tab.list", obj(vec![("workspace_id", workspace.into())]))?.get("tabs").arr().to_vec())
}

pub fn send_text(pane: &str, text: &str) -> Result<(), String> {
    call("pane.send_text", obj(vec![("pane_id", pane.into()), ("text", text.into())])).map(|_| ())
}

pub fn focus(pane: &str) -> Result<(), String> {
    call("pane.focus", obj(vec![("pane_id", pane.into())])).map(|_| ())
}

/// Find a pane by label among `panes`.
pub fn labeled<'a>(panes: &'a [Value], label: &str) -> Option<&'a Value> {
    panes.iter().find(|p| p.get("label").str() == Some(label))
}

pub fn pane_id(p: &Value) -> &str {
    p.get("pane_id").str().unwrap_or("")
}

/// The agent herdr sees running in `pane` (claude, codex…), if any.
pub fn agent_in(pane: &str) -> Option<String> {
    panes(None).ok()?.into_iter().find(|p| pane_id(p) == pane)
        .and_then(|p| p.get("agent").str().map(String::from))
}

/// How the agent running in `pane` treats its own shell commands (crate::permissions),
/// from what runs in the pane's foreground: its command line, the folder it runs in and
/// its environment. None when no agent Corral knows runs there, or herdr or the system
/// don't say.
pub fn agent_permissions(pane: &str) -> Option<crate::permissions::Permissions> {
    let info = call("pane.process_info", obj(vec![("pane_id", pane.into())])).ok()?;
    let home = crate::env::home();
    info.get("process_info").get("foreground_processes").arr().iter()
        .filter_map(|p| p.get("pid").num().map(|pid| pid as i32))
        .find_map(|pid| {
            let args = crate::os::args(pid)?;
            crate::permissions::agent_of(&args)?;
            Some((pid, args))
        })
        .and_then(|(pid, args)| {
            // Without its folder or environment the agent's settings may be elsewhere
            // (a project's, CODEX_HOME…): unknown rather than the defaults' guess, and
            // never another agent's further down the pane.
            let cwd = crate::os::cwd(pid as i64)?;
            let env = crate::os::environ(pid)?;
            let place = crate::permissions::Place { home: &home, cwd: Some(&cwd), env: &env, root: std::path::Path::new("/") };
            crate::permissions::of(&args, &place)
        })
}

/// The source Corral names an agent as waiting under, apart from the pane titles it
/// reports as "corral".
const WAITING_SOURCE: &str = "corral:waiting";

/// Name the agent in `pane` as waiting for the person in herdr's sidebar (`label`,
/// "claude · needs you"), while `agent` is the one in that pane. Display only: the
/// agent's state (working, blocked…) stays herdr's, which an agent's herdr integration
/// owns, Claude Code's included, so herdr takes no state from anyone else.
pub fn show_waiting(pane: &str, agent: &str, label: &str) -> Result<(), String> {
    call("pane.report_metadata", obj(vec![("pane_id", pane.into()), ("source", WAITING_SOURCE.into()), ("agent", agent.into()),
                                          ("display_agent", label.into())])).map(|_| ())
}

/// Take back the name `show_waiting` gave. Harmless when there is none.
pub fn stop_waiting(pane: &str) -> Result<(), String> {
    call("pane.report_metadata", obj(vec![("pane_id", pane.into()), ("source", WAITING_SOURCE.into()), ("clear_display_agent", true.into())])).map(|_| ())
}

pub fn tab_id(p: &Value) -> &str {
    p.get("tab_id").str().unwrap_or("")
}

/// herdr's command line, for what has no socket call here (split, rename, run,
/// tab create, process info, the plugin list). Returns its JSON `result`. Its arguments
/// are on its command line, which any user of the computer reads (`ps`): nothing secret
/// goes in them, and a popup's text goes over the socket (vars::open_popup).
pub fn cli(args: &[&str]) -> Result<Value, String> {
    let bin = std::env::var_os("HERDR_BIN_PATH").map(PathBuf::from)
        .or_else(|| crate::env::which("herdr")).ok_or_else(|| tr("herdr isn't on the PATH", "herdr no está en el PATH"))?;
    let out = Command::new(bin).args(args).output().map_err(|e| trf!("couldn't run herdr: {e}", "no pude ejecutar herdr: {e}"))?;
    let data = json::parse(String::from_utf8_lossy(&out.stdout).trim()).unwrap_or_else(|_| Value::obj());
    if !out.status.success() || !data.get("error").is_null() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let msg = data.get("error").get("message").str().map(String::from)
            .unwrap_or(if stderr.is_empty() { trf!("herdr {} failed", "herdr {} falló", args.join(" ")) } else { stderr });
        return Err(msg);
    }
    Ok(if data.get("result").is_null() { data } else { data.get("result").clone() })
}

/// Type a command in a pane and press Enter.
pub fn run(pane: &str, command: &str) -> Result<(), String> {
    cli(&["pane", "run", pane, command]).map(|_| ())
}

/// Start a command in a pane's shell: typed after a space, then Enter. A shell can
/// ask something as it starts (zsh's compinit about insecure folders, an update
/// check) and take the first key typed as its answer; the space answers it, as no,
/// instead of the command's first letter. Shells set to skip commands that start
/// with a space also leave it out of their history.
pub fn start(pane: &str, command: &str) -> Result<(), String> {
    run(pane, &format!(" {command}"))
}

pub fn rename(pane: &str, label: &str) -> Result<(), String> {
    cli(&["pane", "rename", pane, label]).map(|_| ())
}

/// Split `pane`; the new pane's id.
pub fn split(pane: &str, direction: &str, ratio: Option<f64>, cwd: Option<&str>) -> Result<String, String> {
    let ratio = ratio.map(|r| r.to_string());
    let mut args = vec!["pane", "split", pane, "--direction", direction, "--no-focus"];
    if let Some(r) = &ratio {
        args.extend(["--ratio", r.as_str()]);
    }
    if let Some(c) = cwd {
        args.extend(["--cwd", c]);
    }
    let res = cli(&args)?;
    res.get("pane").get("pane_id").str().map(String::from).ok_or_else(|| tr("herdr didn't say which pane it created", "herdr no dijo qué panel creó").into())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// herdr's replies over the socket, as herdr 0.9.5 gives them: a refusal keeps its code
    /// (here another popup up, which open_popup waits out) apart from its message.
    #[test]
    fn a_refusal_keeps_herdrs_code() {
        let busy = r#"{"id":"corral","error":{"code":"ui_busy","message":"a popup pane is already open"}}"#;
        assert_eq!(reply(busy).unwrap_err(), ("ui_busy".to_string(), "a popup pane is already open".to_string()));
        assert_eq!(reply(r#"{"id":"corral","error":{"message":"no such pane"}}"#).unwrap_err(), (String::new(), "no such pane".to_string()));
        assert_eq!(reply("{\"id\":\"corral\",\"result\":{\"ok\":true}}\n").unwrap().to_json(), r#"{"ok":true}"#);
        assert!(reply("not json").unwrap_err().0.is_empty());
    }

    /// Each answer is the one `herdr status server` of 0.9.5 gave with those arguments and
    /// variables.
    #[test]
    fn a_process_talks_to_the_herdr_that_herdr_says() {
        let socket = |args: &[&str], vars: &[(&str, &str)]| {
            let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
            let found = socket_of(&args, |k| vars.iter().chain(&[("HOME", "/h")]).find(|(n, _)| *n == k).map(|(_, v)| v.into()));
            found.to_string_lossy().into_owned()
        };
        let (default, foo) = ("/h/.config/herdr/herdr.sock", "/h/.config/herdr/sessions/foo/herdr.sock");
        assert_eq!(socket(&["herdr"], &[]), default);
        assert_eq!(socket(&["herdr"], &[("XDG_CONFIG_HOME", "/x")]), "/x/herdr/herdr.sock");
        assert_eq!(socket(&["herdr"], &[("HERDR_SESSION", "foo")]), foo);
        assert_eq!(socket(&["herdr"], &[("HERDR_SESSION", "default")]), default);
        assert_eq!(socket(&["herdr"], &[("HERDR_SOCKET_PATH", "/s"), ("HERDR_SESSION", "foo")]), "/s");
        for session in [&["herdr", "--session", "foo"][..], &["herdr", "--session=foo"]] {
            assert_eq!(socket(session, &[]), foo);
            assert_eq!(socket(session, &[("HERDR_SOCKET_PATH", "/s"), ("HERDR_SESSION", "bar")]), foo);
        }
        assert_eq!(socket(&["herdr", "--session", "default"], &[]), default);
    }
}
