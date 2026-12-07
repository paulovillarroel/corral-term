//! herdr's socket API: one newline-terminated JSON request, one JSON reply.
//! Talking to the socket directly avoids starting the herdr CLI for every call.

use crate::i18n::tr;
use crate::json::{self, obj, Value};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

fn socket_path() -> PathBuf {
    if let Some(p) = std::env::var_os("HERDR_SOCKET_PATH") {
        return PathBuf::from(p);
    }
    crate::env::home().join(".config/herdr/herdr.sock")
}

pub fn call(method: &str, params: Value) -> Result<Value, String> {
    let mut sock = UnixStream::connect(socket_path()).map_err(|e| trf!("couldn't talk to herdr: {e}", "no pude hablar con herdr: {e}"))?;
    sock.set_read_timeout(Some(Duration::from_secs(5))).ok();
    sock.set_write_timeout(Some(Duration::from_secs(5))).ok();
    let request = obj(vec![("id", "corral".into()), ("method", method.into()), ("params", params)]);
    sock.write_all(format!("{}\n", request.to_json()).as_bytes()).map_err(|e| e.to_string())?;
    let mut line = String::new();
    BufReader::new(&sock).read_line(&mut line).map_err(|e| e.to_string())?;
    let reply = json::parse(line.trim())?;
    if !reply.get("error").is_null() {
        let msg = reply.get("error").get("message").str().unwrap_or_else(|| tr("herdr failed", "herdr falló"));
        return Err(msg.to_string());
    }
    Ok(reply.get("result").clone())
}

pub fn panes(workspace: Option<&str>) -> Result<Vec<Value>, String> {
    let params = obj(vec![("workspace_id", workspace.map(Value::from).unwrap_or(Value::Null))]);
    Ok(call("pane.list", params)?.get("panes").arr().to_vec())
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
