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
    // A docker that notes its arguments and keeps one container's state, in shell
    // builtins only: run makes it, rm removes it (unless the file stuck is there, as when
    // Docker can't), inspect says whether it is there.
    let docker = dir.join("bin/docker");
    let (log, box_, stuck) = (dir.join("docker.log"), dir.join("container"), dir.join("stuck"));
    std::fs::write(&docker, format!("#!/bin/sh\necho \"$*\" >> {log}\ncase \"$1\" in\n\
        inspect) read s < {box_} 2>/dev/null; [ \"$s\" = running ] || exit 1; echo running ;;\n\
        rm) [ -e {stuck} ] && exit 1; echo gone > {box_} ;;\n\
        run) echo running > {box_} ;;\nesac\nexit 0\n",
        log = log.display(), box_ = box_.display(), stuck = stuck.display())).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&docker, std::fs::Permissions::from_mode(0o755)).unwrap();
    dir
}

/// corral, run as you would from your own terminal (the palette counts as you too). Its
/// PATH has the test's docker and none other: a docker of the machine's must never run.
fn corral(home: &Path, args: &[&str], yours: bool) -> Output {
    corral_with(home, args, yours, &[])
}

fn corral_with(home: &Path, args: &[&str], yours: bool, vars: &[(&str, &Path)]) -> Output {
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
    for (k, v) in vars {
        cmd.env(k, v);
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
    let log = read(&home.join("docker.log"));
    assert!(log.lines().skip_while(|l| !l.starts_with("run ")).any(|l| l == "rm -f corral-observability"), "{log}");
    assert!(!home.join(".local/share/corral/observability/state.json").exists());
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

fn state(home: &Path) -> String {
    read(&home.join(".local/share/corral/observability/state.json"))
}

/// Whether this user can be kept from a file by its mode (root can't be).
fn modes_hold(file: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let before = std::fs::metadata(file).unwrap().permissions();
    std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o000)).unwrap();
    let held = std::fs::read_to_string(file).is_err();
    std::fs::set_permissions(file, before).unwrap();
    held
}

#[test]
fn off_restores_the_settings_file_on_changed_even_after_claude_config_dir_moves() {
    let home = home("observability-configdir");
    let (a, b) = (home.join("claude-a"), home.join("claude-b"));
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    // B already has a value of the user's own that equals Corral's.
    std::fs::write(b.join("settings.json"), r#"{"env": {"CLAUDE_CODE_ENABLE_TELEMETRY": "1"}}"#).unwrap();
    let on = corral_with(&home, &["observability", "on"], true, &[("CLAUDE_CONFIG_DIR", &a)]);
    assert!(on.status.success(), "{on:?}");
    assert!(read(&a.join("settings.json")).contains("CLAUDE_CODE_ENABLE_TELEMETRY"));
    let off = corral_with(&home, &["observability", "off"], true, &[("CLAUDE_CONFIG_DIR", &b)]);
    assert!(off.status.success(), "{off:?}");
    assert!(!read(&a.join("settings.json")).contains("CLAUDE_CODE_ENABLE_TELEMETRY"), "A, where on added it, is restored");
    assert!(read(&b.join("settings.json")).contains(r#""CLAUDE_CODE_ENABLE_TELEMETRY": "1""#), "B's own value stays");
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn settings_that_cant_be_read_are_left_alone() {
    use std::os::unix::fs::PermissionsExt;
    let home = home("observability-unreadable");
    let settings = home.join(".claude/settings.json");
    std::fs::write(&settings, r#"{"model": "opus", "permissions": {"allow": ["Bash(ls)"]}}"#).unwrap();
    if !modes_hold(&settings) {
        return;
    }
    std::fs::set_permissions(&settings, std::fs::Permissions::from_mode(0o000)).unwrap();
    let on = corral(&home, &["observability", "on"], true);
    std::fs::set_permissions(&settings, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(on.status.success(), "{on:?}");
    assert!(String::from_utf8_lossy(&on.stdout).contains("Claude Code's settings left alone"), "{on:?}");
    assert_eq!(read(&settings), r#"{"model": "opus", "permissions": {"allow": ["Bash(ls)"]}}"#);
    assert!(!state(&home).contains("claude_env_added"), "{}", state(&home));
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn what_off_couldnt_undo_stays_for_the_next_off() {
    use std::os::unix::fs::PermissionsExt;
    let home = home("observability-retry");
    let settings = home.join(".claude/settings.json");
    std::fs::write(&settings, r#"{"model": "opus"}"#).unwrap();
    assert!(corral(&home, &["observability", "on"], true).status.success());

    // Docker can't remove the container: off fails, and keeps everything for next time,
    // but says off, so opening Corral doesn't start it again.
    std::fs::write(home.join("stuck"), "").unwrap();
    let off = corral(&home, &["observability", "off"], true);
    assert!(!off.status.success() && String::from_utf8_lossy(&off.stderr).contains("didn't remove the container"), "{off:?}");
    assert!(state(&home).replace(' ', "").contains(r#""on":false"#) && state(&home).contains("claude_env_added"), "{}", state(&home));
    assert!(read(&settings).contains("CLAUDE_CODE_ENABLE_TELEMETRY"));
    std::fs::remove_file(home.join("stuck")).unwrap();

    // Claude Code's settings can't be changed (no copy can be made beside them): the
    // container goes, the variables stay recorded.
    let dir = home.join(".claude");
    if modes_hold(&settings) {
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
        let off = corral(&home, &["observability", "off"], true);
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(!off.status.success(), "{off:?}");
        assert!(String::from_utf8_lossy(&off.stdout).contains("are still there"), "{off:?}");
        assert!(state(&home).contains("claude_env_added"), "{}", state(&home));
        assert!(read(&settings).contains("CLAUDE_CODE_ENABLE_TELEMETRY"));
    }

    // Once it can, off finishes the job.
    let off = corral(&home, &["observability", "off"], true);
    assert!(off.status.success(), "{off:?}");
    assert!(!read(&settings).contains("CLAUDE_CODE_ENABLE_TELEMETRY") && read(&settings).contains("opus"));
    assert!(state(&home).is_empty());
    let _ = std::fs::remove_dir_all(&home);
}
