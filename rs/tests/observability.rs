//! `corral observability on|off`, with a docker of the test's own that notes each call:
//! what Corral asks Docker for, what it changes in its settings and Claude Code's, and
//! that `off` takes out only what `on` put in.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn home(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("corral-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("bin")).unwrap();
    std::fs::create_dir_all(dir.join(".claude")).unwrap();
    // A docker that answers as a running one would, and notes its arguments.
    let docker = dir.join("bin/docker");
    std::fs::write(&docker, format!("#!/bin/sh\necho \"$*\" >> {}\ncase \"$1\" in inspect) echo running ;; esac\nexit 0\n",
                                    dir.join("docker.log").display())).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&docker, std::fs::Permissions::from_mode(0o755)).unwrap();
    dir
}

/// corral, run as you would from your own terminal (the palette counts as you too). Its
/// PATH has the test's docker and none other: a docker of the machine's must never run.
fn corral(home: &Path, args: &[&str], yours: bool) -> Output {
    let tools = home.join("tools");
    if !tools.exists() {
        std::fs::create_dir_all(&tools).unwrap();
        for t in ["sh", "cat"] {
            std::os::unix::fs::symlink(format!("/bin/{t}"), tools.join(t)).unwrap();
        }
    }
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_corral"));
    cmd.args(args).env_clear().env("HOME", home).env("CORRAL_LANG", "en")
        .env("PATH", format!("{}:{}", home.join("bin").display(), tools.display()));
    if yours {
        cmd.env("HERDR_PLUGIN_ID", "corral");
    }
    cmd.output().unwrap()
}

fn read(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap_or_default()
}

#[test]
fn on_sets_up_grafana_for_corral_and_off_takes_out_only_what_it_put_in() {
    let home = home("observability");
    let settings = home.join(".claude/settings.json");
    std::fs::write(&settings, r#"{"env": {"OTEL_EXPORTER_OTLP_ENDPOINT": "https://otel.example.org", "MINE": "1"}, "model": "opus"}"#).unwrap();

    // An agent can't turn it on: it downloads Grafana and changes Claude Code's settings.
    let agent = corral(&home, &["observability", "on"], false);
    assert!(!agent.status.success() && String::from_utf8_lossy(&agent.stderr).contains("yours to run"), "{agent:?}");
    assert!(read(&home.join("docker.log")).is_empty());

    let on = corral(&home, &["observability", "on"], true);
    let said = String::from_utf8_lossy(&on.stdout);
    assert!(on.status.success(), "{}{}", said, String::from_utf8_lossy(&on.stderr));
    let log = read(&home.join("docker.log"));
    assert!(log.contains("pull -q grafana/otel-lgtm:0.43.0@sha256:"), "{log}");
    let run = log.lines().find(|l| l.starts_with("run ")).unwrap_or_else(|| panic!("no docker run in:\n{log}"));
    for want in ["--name corral-observability", "127.0.0.1:3000:3000", "127.0.0.1:4318:4318", "corral-observability:/data",
                 "GF_ANALYTICS_REPORTING_ENABLED=false", "grafana/otel-lgtm:0.43.0@sha256:"] {
        assert!(run.contains(want), "{want}: {run}");
    }
    let files = home.join(".local/share/corral/observability");
    assert!(read(&files.join("datasources.yaml")).contains("spanEndTimeShift"));
    assert!(read(&files.join("corral-dashboard.json")).contains(r#""uid": "corral""#));
    // The audit log's copy goes to its collector; Claude Code's telemetry where it had none.
    assert!(read(&home.join(".config/corral/config.json")).contains(r#""audit_forward": "otlp""#));
    let claude = read(&settings);
    assert!(claude.contains(r#""CLAUDE_CODE_ENABLE_TELEMETRY": "1""#), "{claude}");
    assert!(claude.contains(r#""OTEL_EXPORTER_OTLP_ENDPOINT": "https://otel.example.org""#), "yours stays: {claude}");
    assert!(said.contains("OTEL_EXPORTER_OTLP_ENDPOINT"), "it says which of yours it kept: {said}");
    assert!(std::fs::read_dir(home.join(".claude")).unwrap().flatten().any(|e| e.file_name().to_string_lossy().contains("before-corral")),
            "a copy of Claude Code's settings is kept");
    // corral doctor and corral observability say it is running.
    let doctor = String::from_utf8_lossy(&corral(&home, &["doctor"], true).stdout).to_string();
    assert!(doctor.lines().any(|l| l.contains("observability") && l.contains("running")), "{doctor}");
    assert!(String::from_utf8_lossy(&corral(&home, &["observability"], true).stdout).contains("running"));

    let off = corral(&home, &["observability", "off"], true);
    assert!(off.status.success(), "{off:?}");
    assert!(read(&home.join("docker.log")).lines().last().is_some_and(|l| l == "rm -f corral-observability"));
    let claude = read(&settings);
    assert!(!claude.contains("CLAUDE_CODE_ENABLE_TELEMETRY") && claude.contains(r#""MINE": "1""#)
            && claude.contains("https://otel.example.org") && claude.contains(r#""model": "opus""#), "{claude}");
    assert!(read(&home.join(".config/corral/config.json")).contains(r#""audit_forward": "off""#));
    assert!(String::from_utf8_lossy(&corral(&home, &["observability"], true).stdout).contains("off"));
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn without_docker_it_says_what_it_needs() {
    let home = home("observability-nodocker");
    std::fs::remove_file(home.join("bin/docker")).unwrap();
    let out = corral(&home, &["observability", "on"], true);
    assert!(!out.status.success() && String::from_utf8_lossy(&out.stderr).contains("install Docker"), "{out:?}");
    assert!(!home.join(".local/share/corral/observability/state.json").exists());
    let _ = std::fs::remove_dir_all(&home);
}
