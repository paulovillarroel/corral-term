//! Local observability, optional (`corral observability on|off|open`): Grafana, with Loki,
//! Tempo and Prometheus, in one Docker container (Grafana's grafana/otel-lgtm image), set
//! up for Corral. Its collector takes the audit log's copy (audit_forward otlp) and Claude
//! Code's telemetry, and Grafana opens on Corral's own dashboard, with each request one
//! click from the agent's trace (Related logs).
//!
//! Optional because of its weight: the image is 3.8 GB on disk, and the container about
//! 630 MB of memory while it runs (Corral itself, 155 MB). It needs Docker, which nothing
//! else in Corral does. The installer offers it once, No by default; this command sets it
//! up or takes it out at any time. Once on, the container starts in the background each
//! time you open Corral, and stays on until you stop it or the machine does.
//!
//! The image is pinned by its SHA-256, the version Corral was tested with, as Corral pins
//! the tools it downloads. Ports listen only on 127.0.0.1. What Grafana keeps is in a
//! Docker volume of its own, which `off` leaves for you to delete.

use crate::env;
use crate::i18n::tr;
use crate::json::{self, Value};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// grafana/otel-lgtm 0.43.0, by the digest of its index (linux/amd64 and linux/arm64).
pub const IMAGE: &str = "grafana/otel-lgtm:0.43.0@sha256:6e5adca86c16a083ab3b0b64a2b023e0edf2ab4aafd2135482fabc2e0e443de2";
/// The container's name, and its data volume's.
pub const CONTAINER: &str = "corral-observability";
/// Where Grafana answers, and Corral's dashboard in it.
pub const GRAFANA: &str = "http://localhost:3000";
pub const DASHBOARD: &str = "http://localhost:3000/d/corral/corral";

/// Claude Code's telemetry, sent to the container's collector: what the Observability page
/// tells you to add by hand. Added only where you have no value of your own.
pub const CLAUDE_ENV: &[(&str, &str)] = &[
    ("CLAUDE_CODE_ENABLE_TELEMETRY", "1"),
    ("CLAUDE_CODE_ENHANCED_TELEMETRY_BETA", "1"),
    ("OTEL_TRACES_EXPORTER", "otlp"),
    ("OTEL_LOGS_EXPORTER", "otlp"),
    ("OTEL_METRICS_EXPORTER", "otlp"),
    ("OTEL_EXPORTER_OTLP_METRICS_TEMPORALITY_PREFERENCE", "cumulative"),
    ("OTEL_EXPORTER_OTLP_PROTOCOL", "http/protobuf"),
    ("OTEL_EXPORTER_OTLP_ENDPOINT", "http://localhost:4318"),
];

/// The image's data sources, with Tempo's Related logs set to open Corral's lines: by the
/// span's id (corral eval), or by the agent's tool call id (outside lines, written at the
/// end of the turn, hence the two hours after the span). `$$` is a `$` to Grafana.
const DATASOURCES: &str = r#"apiVersion: 1

datasources:
  - name: Prometheus
    type: prometheus
    uid: prometheus
    url: http://127.0.0.1:9090
    editable: true
    jsonData:
      timeInterval: 60s
      exemplarTraceIdDestinations:
        - name: trace_id
          datasourceUid: tempo
          urlDisplayLabel: "Trace: $${__value.raw}"

  - name: Tempo
    type: tempo
    uid: tempo
    url: http://127.0.0.1:3200
    editable: true
    jsonData:
      tracesToLogsV2:
        datasourceUid: "loki"
        customQuery: true
        query: '{service_name="corral"} | span_id = "$${__span.spanId}" or (corral_call != "" and corral_call = "$${__span.tags["gen_ai.tool.call.id"]}")'
        spanStartTimeShift: "-1m"
        spanEndTimeShift: "2h"
      serviceMap:
        datasourceUid: "prometheus"
      search:
        hide: false
      nodeGraph:
        enabled: true
      lokiSearch:
        datasourceUid: "loki"

  - name: Loki
    type: loki
    uid: loki
    url: http://127.0.0.1:3100
    editable: true
    jsonData:
      derivedFields:
        - name: "trace_id"
          matcherType: "label"
          matcherRegex: "trace_id"
          url: "$${__value.raw}"
          datasourceUid: "tempo"
          urlDisplayLabel: "Trace: $${__value.raw}"

  - name: Pyroscope
    type: grafana-pyroscope-datasource
    uid: pyroscope
    url: http://127.0.0.1:4040
"#;

/// Corral's dashboard, beside the image's own.
const DASHBOARDS: &str = r#"apiVersion: 1

providers:
  - name: "Corral"
    type: file
    options:
      path: /otel-lgtm/corral-dashboard.json
      foldersFromFilesStructure: false
"#;

const DASHBOARD_JSON: &str = include_str!("observe-dashboard.json");

/// Where Corral keeps the files it gives the container, and how it set things up.
fn dir() -> PathBuf {
    env::data_dir().join("observability")
}

fn state_file() -> PathBuf {
    dir().join("state.json")
}

/// Whether local observability is on: set up with `corral observability on`.
pub fn is_on() -> bool {
    env::read_json(&state_file()).get("on") == &Value::Bool(true)
}

/// `docker`, when it is installed.
fn docker() -> Option<PathBuf> {
    env::which("docker")
}

/// Whether Docker answers: installed, and its daemon running. Quick enough to ask once
/// at installation; `docker version` fails fast without a daemon.
pub fn docker_ready() -> bool {
    // net: local (Docker's daemon, on this machine)
    docker().is_some_and(|docker| Command::new(docker).args(["version", "--format", "{{.Server.Version}}"])
        .stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success()))
}

/// The container's state as Docker says it (running, exited, created…); None when
/// there is no such container or no Docker.
fn container_state() -> Option<String> {
    // net: local (Docker's daemon)
    let out = Command::new(docker()?).args(["inspect", "-f", "{{.State.Status}}", CONTAINER])
        .stderr(Stdio::null()).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string()).filter(|s| !s.is_empty())
}

/// What the container's programs would otherwise send out on their own, turned off:
/// Grafana's, Loki's, Tempo's and Pyroscope's anonymous usage reports, Grafana's checks
/// for new versions of itself and its plugins, its news feed, Gravatar, and the update
/// of its plugins at each start. What stays is the first start's download of the plugins
/// the image installs (Grafana checks their signatures), listed on the security page.
const QUIET: &[(&str, &str)] = &[
    ("GF_ANALYTICS_REPORTING_ENABLED", "false"),
    ("GF_ANALYTICS_CHECK_FOR_UPDATES", "false"),
    ("GF_ANALYTICS_CHECK_FOR_PLUGIN_UPDATES", "false"),
    ("GF_NEWS_NEWS_FEED_ENABLED", "false"),
    ("GF_SECURITY_DISABLE_GRAVATAR", "true"),
    ("GF_PLUGINS_PREINSTALL_AUTO_UPDATE", "false"),
    ("LOKI_EXTRA_ARGS", "-reporting.enabled=false"),
    ("TEMPO_EXTRA_ARGS", "-reporting.enabled=false"),
    ("PYROSCOPE_EXTRA_ARGS", "-usage-stats.enabled=false"),
];

/// `docker run`'s arguments for the container: ports on 127.0.0.1 only (Grafana, and the
/// collector's OTLP over gRPC and HTTP), its data in a volume of its own, Corral's files,
/// read-only, in place of the image's data sources and beside its dashboards, and its
/// programs kept from reporting out (QUIET).
fn run_args(files: &Path) -> Vec<String> {
    let bind = |name: &str, at: &str| format!("type=bind,src={},dst={at},readonly", files.join(name).display());
    let mut args: Vec<String> = ["run", "-d", "--name", CONTAINER, "--label", "dev.corral-term=observability",
        "-p", "127.0.0.1:3000:3000", "-p", "127.0.0.1:4317:4317", "-p", "127.0.0.1:4318:4318"]
        .iter().map(|s| s.to_string()).collect();
    args.extend(["-v".to_string(), format!("{CONTAINER}:/data")]);
    for (k, v) in QUIET {
        args.extend(["-e".to_string(), format!("{k}={v}")]);
    }
    for (name, at) in [("datasources.yaml", "/otel-lgtm/grafana/conf/provisioning/datasources/grafana-datasources.yaml"),
                       ("dashboards.yaml", "/otel-lgtm/grafana/conf/provisioning/dashboards/corral.yaml"),
                       ("corral-dashboard.json", "/otel-lgtm/corral-dashboard.json")] {
        args.extend(["--mount".to_string(), bind(name, at)]);
    }
    args.push(IMAGE.to_string());
    args
}

/// Claude Code's settings with its telemetry sent to the container: each of CLAUDE_ENV
/// that you have no value for. Returns the new settings, the names it added, and the ones
/// you had with another value, which stay yours. None when `env` isn't an object.
fn with_telemetry(settings: &Value) -> Option<(Value, Vec<String>, Vec<String>)> {
    let mut out = settings.clone();
    let mut envs = match settings.get("env") {
        Value::Null => Value::obj(),
        e @ Value::Obj(_) => e.clone(),
        _ => return None,
    };
    let (mut added, mut theirs) = (Vec::new(), Vec::new());
    for (k, v) in CLAUDE_ENV {
        match envs.get(k).str() {
            None if envs.get(k).is_null() => {
                envs.set(k, (*v).into());
                added.push(k.to_string());
            }
            Some(have) if have == *v => {}
            _ => theirs.push(k.to_string()),
        }
    }
    out.set("env", envs);
    Some((out, added, theirs))
}

/// Claude Code's settings without what with_telemetry added: the names in `added` that
/// still hold Corral's value. An `env` left empty goes too.
fn without_telemetry(settings: &Value, added: &[String]) -> Value {
    let mut out = settings.clone();
    let Value::Obj(_) = settings.get("env") else { return out };
    let mut envs = settings.get("env").clone();
    for (k, v) in CLAUDE_ENV {
        if added.iter().any(|a| a == k) && envs.get(k).str() == Some(v) {
            envs.remove(k);
        }
    }
    if matches!(&envs, Value::Obj(items) if items.is_empty()) {
        out.remove("env");
    } else {
        out.set("env", envs);
    }
    out
}

fn claude_settings() -> PathBuf {
    crate::install::claude_dir().join("settings.json")
}

/// Whether Claude Code is here: its command, or its folder.
fn claude_here() -> bool {
    env::which("claude").is_some() || crate::install::claude_dir().is_dir()
}

/// Change Claude Code's settings.json at `path` with `change`, keeping a copy of it
/// beside it, as the installer does. Ok(false) when nothing changed. Only a file that
/// isn't there counts as empty: one that can't be read is left alone.
fn change_claude(path: &Path, change: impl FnOnce(&Value) -> Option<Value>) -> Result<bool, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => Some(t),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.to_string()),
    };
    let now = match text.as_deref() {
        Some(t) => json::parse(t).map_err(|_| tr("it isn't plain JSON", "no es JSON simple").to_string())?,
        None => Value::obj(),
    };
    let Some(new) = change(&now) else { return Err(tr("its env isn't an object", "su env no es un objeto").into()) };
    if new == now {
        return Ok(false);
    }
    let mut saved = Vec::new();
    if text.is_some() && !crate::install::backup(path, &mut saved) {
        return Err(tr("I couldn't keep a copy of it beside it", "no pude guardar una copia junto a él").into());
    }
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    crate::install::write_settings(path, text.as_deref(), &(new.to_json_pretty(2) + "\n"))?;
    Ok(true)
}

/// An object's keys and values; none for anything else.
fn entries(v: &Value) -> &[(String, Value)] {
    match v {
        Value::Obj(e) => e,
        _ => &[],
    }
}

/// What Corral added to Claude Code's settings, by the file it added it to: `on` keeps
/// the path, so `off` restores that file even when CLAUDE_CONFIG_DIR has changed since.
fn added_by_file(state: &Value) -> Vec<(String, Vec<String>)> {
    entries(state.get("claude_env_added")).iter()
        .map(|(path, keys)| (path.clone(), keys.arr().iter().filter_map(|k| k.str().map(String::from)).collect()))
        .collect()
}

/// A line of what was done, as the installer prints its steps.
fn say(ok: bool, text: &str) {
    println!("  {} {text}", if ok { "✓" } else { "!" });
}

/// `corral observability on`: Docker's image, pulled; the container, made new with
/// Corral's files; the audit log's copy, to its collector, unless it already goes
/// somewhere; Claude Code's telemetry, where you have none of your own. Run again, it
/// sets everything up again, the data kept.
pub fn on() -> Result<(), String> {
    if crate::theme::agent_caller() {
        return Err(tr("corral observability is yours to run, from your terminal: it downloads Grafana and changes your agent's settings",
                      "corral observability lo corres tú, desde tu terminal: descarga Grafana y cambia los ajustes de tu agente").into());
    }
    let Some(docker) = docker() else {
        return Err(tr("local observability runs in Docker, which isn't installed: install Docker (Docker Desktop, OrbStack or Docker Engine) and run corral observability on again",
                      "la observabilidad local corre en Docker, que no está instalado: instala Docker (Docker Desktop, OrbStack o Docker Engine) y vuelve a correr corral observability on").into());
    };
    if !docker_ready() {
        return Err(tr("Docker is installed, but it isn't running: start it and run corral observability on again",
                      "Docker está instalado, pero no está corriendo: ábrelo y vuelve a correr corral observability on").into());
    }
    let files = dir();
    std::fs::create_dir_all(&files).map_err(|e| e.to_string())?;
    for (name, body) in [("datasources.yaml", DATASOURCES), ("dashboards.yaml", DASHBOARDS), ("corral-dashboard.json", DASHBOARD_JSON)] {
        std::fs::write(files.join(name), body).map_err(|e| format!("{}: {e}", files.join(name).display()))?;
    }
    println!("{}", tr("Grafana's image, the version Corral was tested with (about 1 GB to download the first time, 3.8 GB on disk):",
                      "La imagen de Grafana, la versión con que se probó Corral (cerca de 1 GB de descarga la primera vez, 3,8 GB en disco):"));
    // net: observability (Grafana's image, from Docker Hub)
    let pulled = Command::new(&docker).args(["pull", "-q", IMAGE]).status().map_err(|e| e.to_string())?;
    if !pulled.success() {
        return Err(tr("Docker couldn't download Grafana's image; what it said is above", "Docker no pudo descargar la imagen de Grafana; lo que dijo está arriba").into());
    }
    // Made new each time, so it always has this version's files and image; the volume
    // keeps what Grafana stored.
    let _ = Command::new(&docker).args(["rm", "-f", CONTAINER]).stdout(Stdio::null()).stderr(Stdio::null()).status(); // net: local
    // net: observability (at its first start, Grafana fetches the plugins the image installs)
    let run = Command::new(&docker).args(run_args(&files)).stdout(Stdio::null()).stderr(Stdio::piped()).output().map_err(|e| e.to_string())?;
    if !run.status.success() {
        let said = String::from_utf8_lossy(&run.stderr).trim().to_string();
        let ports = if said.contains("port is already allocated") || said.contains("address already in use") {
            tr(" (ports 3000, 4317 and 4318 on 127.0.0.1 must be free: another Grafana or collector may have them)",
               " (los puertos 3000, 4317 y 4318 en 127.0.0.1 tienen que estar libres: otro Grafana o colector puede tenerlos)")
        } else {
            ""
        };
        return Err(trf!("Docker couldn't start the container{ports}: {said}", "Docker no pudo iniciar el contenedor{ports}: {said}"));
    }
    say(true, &trf!("Grafana, Loki, Tempo and Prometheus in the container {CONTAINER}, on 127.0.0.1 only; its data in the volume {CONTAINER}",
                    "Grafana, Loki, Tempo y Prometheus en el contenedor {CONTAINER}, solo en 127.0.0.1; sus datos en el volumen {CONTAINER}"));

    let mut state = env::read_json(&state_file());
    state.set("on", true.into());
    // The audit log's copy, to its collector: unless it already goes elsewhere, which stays.
    let cfg = env::config();
    match crate::audit::forward_command(&cfg) {
        None => {
            crate::theme::apply_confirmed(&[("audit_forward", "otlp")])?;
            state.set("forward_set", true.into());
            say(true, tr("the audit log's copy goes to its collector (audit_forward otlp)", "la copia del registro de auditoría va a su colector (audit_forward otlp)"));
        }
        Some(cmd) if crate::otlp::target(&cmd).as_deref() == Some(crate::otlp::DEFAULT_ENDPOINT) =>
            say(true, tr("the audit log's copy already goes to a collector here (audit_forward otlp)", "la copia del registro de auditoría ya va a un colector aquí (audit_forward otlp)")),
        Some(cmd) => say(false, &trf!("the audit log's copy goes to {}, as you set it, so Corral's lines won't reach this Grafana; corral config audit_forward otlp sends them here",
                                       "la copia del registro de auditoría va a {}, como la dejaste, así que las líneas de Corral no llegarán a este Grafana; corral config audit_forward otlp las manda aquí",
                                       crate::audit::forward_shown(&cmd))),
    }
    // Claude Code's telemetry, where it has none of its own.
    if claude_here() {
        let path = claude_settings();
        let mut added = Vec::new();
        let mut theirs = Vec::new();
        let changed = change_claude(&path, |now| {
            let (new, a, t) = with_telemetry(now)?;
            added = a;
            theirs = t;
            Some(new)
        });
        // The closure ran once, in change_claude; added and theirs hold what it found.
        match changed {
            Ok(_) => {
                let key = path.to_string_lossy().into_owned();
                let mut kept: Vec<String> = state.get("claude_env_added").get(&key).arr().iter().filter_map(|v| v.str().map(String::from)).collect();
                for a in &added {
                    if !kept.contains(a) {
                        kept.push(a.clone());
                    }
                }
                if !kept.is_empty() {
                    let mut by_file = state.get("claude_env_added").clone();
                    if !matches!(by_file, Value::Obj(_)) {
                        by_file = Value::obj();
                    }
                    by_file.set(&key, Value::Arr(kept.iter().map(|k| Value::from(k.as_str())).collect()));
                    state.set("claude_env_added", by_file);
                }
                if theirs.is_empty() {
                    say(true, tr("Claude Code's telemetry and tracing go to it too (env in ~/.claude/settings.json); restart Claude Code for it to take them",
                                 "la telemetría y las trazas de Claude Code también van ahí (env en ~/.claude/settings.json); reinicia Claude Code para que las tome"));
                } else {
                    say(false, &trf!("Claude Code's telemetry: you already had {}, with values of your own, which stay; the rest goes to it (restart Claude Code)",
                                     "telemetría de Claude Code: ya tenías {}, con valores tuyos, que se quedan; el resto va ahí (reinicia Claude Code)", theirs.join(", ")));
                }
            }
            Err(e) => say(false, &trf!("Claude Code's settings left alone ({e}); the Observability page says what to add by hand",
                                       "no toqué los ajustes de Claude Code ({e}); la página de Observabilidad dice qué agregar a mano")),
        }
    }
    env::write_json(&state_file(), &state);
    println!("\n{}", trf!("Open it with corral observability open, or from the palette (ctrl+b space): {DASHBOARD}. It starts by itself each time you open Corral.",
                          "Ábrelo con corral observability open, o desde la paleta (ctrl+b space): {DASHBOARD}. Arranca solo cada vez que abres Corral."));
    Ok(())
}

/// `corral observability off`: the container stopped and removed, the audit log's copy
/// off if Corral set it, and the telemetry Corral added to Claude Code's settings taken
/// out. The volume with what Grafana stored stays, for you to delete.
pub fn off() -> Result<(), String> {
    if crate::theme::agent_caller() {
        return Err(tr("corral observability is yours to run, from your terminal", "corral observability lo corres tú, desde tu terminal").into());
    }
    take_out()
}

/// What `off` does, also at `corral uninstall`. Each part that is undone leaves the
/// state file; a part that fails stays in it, so `off` run again finishes the job. The
/// state says off from the start, so the container isn't started again meanwhile.
fn take_out() -> Result<(), String> {
    let mut state = env::read_json(&state_file());
    state.set("on", false.into());
    env::write_json(&state_file(), &state);
    if let Some(docker) = docker() {
        let _ = Command::new(&docker).args(["rm", "-f", CONTAINER]).stdout(Stdio::null()).stderr(Stdio::null()).status(); // net: local
        // Gone, or never there, is what counts; Docker's answer to rm varies by version.
        if container_state().is_some() {
            return Err(trf!("Docker didn't remove the container {CONTAINER}; with Docker running, corral observability off again finishes the job",
                            "Docker no quitó el contenedor {CONTAINER}; con Docker corriendo, corral observability off otra vez termina el trabajo"));
        }
        say(true, &trf!("the container {CONTAINER} stopped and removed", "el contenedor {CONTAINER} detenido y quitado"));
    }
    if state.get("forward_set") == &Value::Bool(true) {
        if crate::audit::forward_command(&env::config()).as_deref() == Some("otlp") {
            crate::theme::apply_confirmed(&[("audit_forward", "off")])?;
            say(true, tr("the audit log's copy, off again (audit_forward off)", "la copia del registro de auditoría, apagada otra vez (audit_forward off)"));
        }
        state.remove("forward_set");
        env::write_json(&state_file(), &state);
    }
    let mut left = Value::obj();
    for (file, added) in added_by_file(&state) {
        match change_claude(Path::new(&file), |now| Some(without_telemetry(now, &added))) {
            Ok(_) => say(true, &trf!("the telemetry Corral added to Claude Code's settings ({file}), taken out (restart Claude Code)",
                                     "la telemetría que Corral agregó a los ajustes de Claude Code ({file}), quitada (reinicia Claude Code)")),
            Err(e) => {
                say(false, &trf!("Claude Code's settings ({file}) left alone ({e}): {} are still there",
                                 "no toqué los ajustes de Claude Code ({file}) ({e}): {} siguen ahí", added.join(", ")));
                left.set(&file, Value::Arr(added.iter().map(|k| Value::from(k.as_str())).collect()));
            }
        }
    }
    if entries(&left).is_empty() {
        let _ = std::fs::remove_file(state_file());
    } else {
        state.set("claude_env_added", left);
        env::write_json(&state_file(), &state);
    }
    println!("\n{}", trf!("What Grafana stored is still in the volume {CONTAINER}: docker volume rm {CONTAINER} deletes it.",
                          "Lo que guardó Grafana sigue en el volumen {CONTAINER}: docker volume rm {CONTAINER} lo borra."));
    if state_file().exists() {
        return Err(tr("part of it couldn't be undone (above); corral observability off again finishes the job",
                      "una parte no se pudo deshacer (arriba); corral observability off otra vez termina el trabajo").into());
    }
    Ok(())
}

/// Start the container, without waiting for it: when you open Corral, so Grafana is there
/// while you work. Nothing when observability is off.
pub fn start_in_background() {
    if !is_on() {
        return;
    }
    if let Some(docker) = docker() {
        let _ = env::spawn_detached(Command::new(docker).args(["start", CONTAINER]), None); // net: observability
    }
}

/// `corral observability open`: the container started if it isn't, and Corral's dashboard
/// in the browser once Grafana answers.
pub fn open() -> Result<(), String> {
    if !is_on() {
        return Err(tr("local observability is off: corral observability on sets it up (Grafana in Docker)",
                      "la observabilidad local está apagada: corral observability on la deja lista (Grafana en Docker)").into());
    }
    let docker = docker().ok_or_else(|| tr("Docker isn't installed", "Docker no está instalado").to_string())?;
    if container_state().as_deref() != Some("running") {
        // net: observability (the container, started)
        let started = Command::new(&docker).args(["start", CONTAINER]).stdout(Stdio::null()).stderr(Stdio::piped()).output().map_err(|e| e.to_string())?;
        if !started.status.success() {
            return Err(trf!("Docker couldn't start {CONTAINER}: {}; corral observability on makes it again",
                            "Docker no pudo iniciar {CONTAINER}: {}; corral observability on lo vuelve a crear",
                            String::from_utf8_lossy(&started.stderr).trim()));
        }
    }
    // Grafana takes a few seconds after the container starts.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while !grafana_answers() {
        if std::time::Instant::now() > deadline {
            return Err(trf!("Grafana didn't answer at {GRAFANA} within a minute; docker logs {CONTAINER} says why",
                            "Grafana no respondió en {GRAFANA} en un minuto; docker logs {CONTAINER} dice por qué"));
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    match crate::plots::browser_argv(DASHBOARD) {
        Some(argv) => {
            let mut cmd = Command::new(&argv[0]);
            cmd.args(&argv[1..]);
            env::spawn_detached(&mut cmd, None).map_err(|e| e.to_string())?;
            println!("{DASHBOARD}");
        }
        None => println!("{DASHBOARD}"),
    }
    Ok(())
}

/// Whether Grafana answers its health check.
fn grafana_answers() -> bool {
    // net: local (Grafana on 127.0.0.1)
    env::which("curl").is_some_and(|curl| Command::new(curl)
        .args(["-q", "-s", "-f", "-o", "/dev/null", "--noproxy", "*", "--max-time", "2", &format!("{GRAFANA}/api/health")])
        .status().is_ok_and(|s| s.success()))
}

/// For corral doctor: None when observability is off; else whether it is well, and what
/// to say.
pub fn doctor() -> Option<(bool, String)> {
    if !is_on() {
        return None;
    }
    Some(match container_state().as_deref() {
        Some("running") => (true, trf!("Grafana at {GRAFANA}, running; Corral's dashboard: {DASHBOARD}",
                                       "Grafana en {GRAFANA}, corriendo; el tablero de Corral: {DASHBOARD}")),
        Some(other) => (true, trf!("Grafana's container is {other}: it starts when you open Corral, or with corral observability open",
                                   "el contenedor de Grafana está {other}: arranca al abrir Corral, o con corral observability open")),
        None if docker().is_none() => (false, tr("on, but Docker isn't installed anymore: install it, or corral observability off",
                                                 "encendida, pero Docker ya no está instalado: instálalo, o corral observability off").into()),
        None => (false, trf!("on, but the container {CONTAINER} isn't there: corral observability on makes it again",
                             "encendida, pero el contenedor {CONTAINER} no está: corral observability on lo vuelve a crear")),
    })
}

/// At `corral uninstall`: the container goes, its volume and the telemetry in Claude
/// Code's settings as `off` leaves them. Without the check for an agent that `off` has:
/// whoever may remove Corral may remove this, which only takes out what Corral put in.
/// Err says what is left, for the uninstaller to show.
pub fn uninstall() -> Result<(), String> {
    if !state_file().exists() {
        return Ok(());
    }
    take_out().map_err(|e| trf!("{e}. Without Corral: docker rm -f {CONTAINER}, and the telemetry variables in Claude Code's settings, by hand",
                                "{e}. Sin Corral: docker rm -f {CONTAINER}, y las variables de telemetría en los ajustes de Claude Code, a mano"))
}

fn usage() -> &'static str {
    tr("usage: corral observability [on | off | open]\n  on    Grafana, Loki, Tempo and Prometheus in Docker, set up for Corral and Claude Code\n  off   take the container out (its data stays in a Docker volume)\n  open  Corral's dashboard in the browser\n  With nothing after it, whether it is on.",
       "uso: corral observability [on | off | open]\n  on    Grafana, Loki, Tempo y Prometheus en Docker, listos para Corral y Claude Code\n  off   quitar el contenedor (sus datos quedan en un volumen de Docker)\n  open  el tablero de Corral en el navegador\n  Sin nada después, si está encendida.")
}

pub fn run(args: &[String]) -> Result<(), String> {
    if env::wants_help(args) {
        println!("{}", usage());
        return Ok(());
    }
    match args.first().map(String::as_str) {
        Some("on") => on(),
        Some("off") => off(),
        Some("open") => open(),
        None => {
            match doctor() {
                None => println!("{}", tr("Local observability is off. corral observability on sets up Grafana in Docker: see the Observability page.",
                                          "La observabilidad local está apagada. corral observability on deja Grafana listo en Docker: mira la página de Observabilidad.")),
                Some((_, said)) => println!("{said}"),
            }
            Ok(())
        }
        Some(other) => Err(trf!("unknown option {other}\n{}", "opción desconocida {other}\n{}", usage())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_container_listens_only_here_and_uses_the_pinned_image() {
        let args = run_args(Path::new("/home/me/.local/share/corral/observability"));
        for port in ["3000", "4317", "4318"] {
            assert!(args.contains(&format!("127.0.0.1:{port}:{port}")), "{args:?}");
        }
        assert!(!args.iter().any(|a| a.starts_with("0.0.0.0") || a == "-P"), "{args:?}");
        assert_eq!(args.last().map(String::as_str), Some(IMAGE));
        assert!(IMAGE.contains("@sha256:"), "pinned by digest");
        assert!(args.contains(&format!("{CONTAINER}:/data")), "{args:?}");
        assert!(args.iter().any(|a| a.contains("dst=/otel-lgtm/grafana/conf/provisioning/datasources/grafana-datasources.yaml,readonly")), "{args:?}");
        for quiet in ["GF_ANALYTICS_REPORTING_ENABLED=false", "GF_ANALYTICS_CHECK_FOR_UPDATES=false", "LOKI_EXTRA_ARGS=-reporting.enabled=false",
                      "TEMPO_EXTRA_ARGS=-reporting.enabled=false", "PYROSCOPE_EXTRA_ARGS=-usage-stats.enabled=false"] {
            assert!(args.windows(2).any(|w| w[0] == "-e" && w[1] == quiet), "{quiet}: {args:?}");
        }
    }

    #[test]
    fn related_logs_opens_corrals_lines() {
        assert!(DATASOURCES.contains(r#"span_id = "$${__span.spanId}""#));
        assert!(DATASOURCES.contains(r#"corral_call = "$${__span.tags["gen_ai.tool.call.id"]}""#));
        assert!(DATASOURCES.contains(r#"spanEndTimeShift: "2h""#));
        // No `${` that Grafana would read as an environment variable.
        assert!(!DATASOURCES.replace("$${", "").contains("${"));
    }

    #[test]
    fn the_dashboard_is_json_and_reads_corrals_lines() {
        let d = json::parse(DASHBOARD_JSON).expect("the dashboard is JSON");
        assert_eq!(d.get("uid").str(), Some("corral"));
        let panels = d.get("panels").arr();
        assert!(panels.len() >= 6);
        for p in panels {
            assert_eq!(p.get("datasource").get("uid").str(), Some("loki"), "{}", p.get("title").str().unwrap_or(""));
            for t in p.get("targets").arr() {
                let expr = t.get("expr").str().unwrap_or("");
                assert!(expr.contains(r#"{service_name="corral"}"#) && expr.contains(r#"corral_project=~"$project""#), "{expr}");
            }
        }
    }

    #[test]
    fn telemetry_is_added_only_where_you_have_none() {
        let mut have = Value::obj();
        let mut envs = Value::obj();
        envs.set("OTEL_EXPORTER_OTLP_ENDPOINT", "https://otel.example.org".into());
        envs.set("OTEL_TRACES_EXPORTER", "otlp".into());
        envs.set("MY_OWN", "x".into());
        have.set("env", envs);
        have.set("hooks", Value::obj());
        let (new, added, theirs) = with_telemetry(&have).unwrap();
        assert_eq!(theirs, vec!["OTEL_EXPORTER_OTLP_ENDPOINT".to_string()]);
        assert!(!added.contains(&"OTEL_TRACES_EXPORTER".to_string()), "the same value is yours already");
        assert_eq!(added.len(), CLAUDE_ENV.len() - 2);
        assert_eq!(new.get("env").get("OTEL_EXPORTER_OTLP_ENDPOINT").str(), Some("https://otel.example.org"));
        assert_eq!(new.get("env").get("MY_OWN").str(), Some("x"));
        assert!(!new.get("hooks").is_null());
        // Taken out again: only what was added, and only while it holds Corral's value.
        let mut changed = new.clone();
        let mut e = changed.get("env").clone();
        e.set("OTEL_LOGS_EXPORTER", "none".into());
        changed.set("env", e);
        let back = without_telemetry(&changed, &added);
        assert_eq!(back.get("env").get("OTEL_LOGS_EXPORTER").str(), Some("none"), "you changed it: it stays");
        assert_eq!(back.get("env").get("OTEL_TRACES_EXPORTER").str(), Some("otlp"), "it was yours");
        assert!(back.get("env").get("CLAUDE_CODE_ENABLE_TELEMETRY").is_null());
        assert_eq!(back.get("env").get("MY_OWN").str(), Some("x"));
        // An env that only Corral filled goes whole.
        let (fresh, added, _) = with_telemetry(&Value::obj()).unwrap();
        assert!(without_telemetry(&fresh, &added).get("env").is_null());
        // An env that isn't an object is left alone.
        let mut odd = Value::obj();
        odd.set("env", "x".into());
        assert!(with_telemetry(&odd).is_none());
    }
}
