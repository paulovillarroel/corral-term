//! What an agent did outside Corral in a turn: the end-of-turn hook (`corral _turn-review
//! AGENT`, the hook's input on stdin) reads the agent's transcript and records, once each,
//! the shell commands that ran R or Python and the data files the agent opened itself.
//! Without herdr the hook needs only the agent's pane (HERDR_PANE_ID), which names it in
//! the log.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

fn empty_home(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("corral-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join(".config/corral")).unwrap();
    std::fs::create_dir_all(dir.join("proj/data")).unwrap();
    std::fs::write(dir.join(".config/corral/config.json"), r#"{"update_check":"off","telemetry":"off","turn_review":"off"}"#).unwrap();
    dir
}

fn corral(home: &Path, args: &[&str], stdin: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_corral"))
        .args(args)
        .env_clear()
        .env("HOME", home)
        .env("PATH", "/usr/bin:/bin")
        .env("CORRAL_LANG", "en")
        .env("HERDR_PANE_ID", "w1:p2")
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(stdin.as_bytes()).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
    out
}

/// A line of Claude Code's transcript: what the user typed, or a tool call of the agent's.
fn typed(text: &str) -> String {
    format!(r#"{{"type":"user","message":{{"role":"user","content":"{text}"}}}}"#)
}

fn bash(id: &str, command: &str) -> String {
    let command = command.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n");
    format!(r#"{{"type":"assistant","message":{{"content":[{{"type":"tool_use","id":"{id}","name":"Bash","input":{{"command":"{command}"}}}}]}}}}"#)
}

fn outside(home: &Path) -> Vec<String> {
    std::fs::read_to_string(home.join(".local/state/corral/audit.jsonl")).unwrap_or_default()
        .lines().filter(|l| l.contains(r#""decision":"outside""#)).map(String::from).collect()
}

#[test]
fn a_turn_s_commands_and_reads_outside_corral_are_recorded_once() {
    let home = empty_home("outside");
    let proj = home.join("proj");
    let transcript = home.join("transcript.jsonl");
    let read = format!(r#"{{"type":"assistant","message":{{"content":[{{"type":"tool_use","id":"t4","name":"Read","input":{{"file_path":"{}"}}}}]}}}}"#,
                       proj.join("data/patients.csv").display());
    let mut lines = vec![
        typed("Earlier question"),
        bash("t0", "head data/old.csv"),
        typed("Share of adults?"),
        bash("t1", "corral eval <<'EOF'\nmean(read.csv('data/patients.csv')$age)\nEOF"),
        bash("t2", "head -5 data/patients.csv"),
        bash("t3", "cd proj && Rscript -e 'mean(1:3)'"),
        read,
        bash("t5", "git status"),
    ];
    std::fs::write(&transcript, lines.join("\n") + "\n").unwrap();
    let input = |again: bool| format!(r#"{{"session_id":"s","transcript_path":"{}","cwd":"{}","stop_hook_active":{again}}}"#,
                                      transcript.display(), proj.display());

    // The turn's head, Rscript and Read: not corral eval, git, or the turn before it. The
    // user hears nothing outside a sensitive project.
    let out = corral(&home, &["_turn-review", "claude"], &input(false));
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "");
    let rec = outside(&home);
    assert_eq!(rec.len(), 3, "{rec:#?}");
    assert!(rec[0].contains(r#""call":"t2""#) && rec[0].contains(r#""reads":["data/patients.csv"]"#) && rec[0].contains(r#""agent_pane":"w1:p2""#), "{}", rec[0]);
    // Its project, with no console: where the agent works, under the home folder as ~/….
    assert!(rec.iter().all(|r| r.contains(r#""project":"~/proj""#)), "{rec:#?}");
    assert!(rec[1].contains(r#""call":"t3""#) && rec[1].contains(r#""runs":["Rscript"]"#), "{}", rec[1]);
    assert!(rec[2].contains(r#""call":"t4""#) && rec[2].contains(r#""lang":"read""#), "{}", rec[2]);

    // The turn the agent continues after a review: what is new, only.
    lines.push(bash("t6", "cat data/visits.csv"));
    std::fs::write(&transcript, lines.join("\n") + "\n").unwrap();
    corral(&home, &["_turn-review", "claude"], &input(true));
    let rec = outside(&home);
    assert_eq!(rec.len(), 4, "{rec:#?}");
    assert!(rec[3].contains(r#""call":"t6""#), "{}", rec[3]);

    // The summary counts them apart from the requests.
    let summary = String::from_utf8_lossy(&corral(&home, &["audit", "--summary", "--today"], "").stdout).to_string();
    assert!(summary.contains("Outside Corral: 1 commands of the agents' ran R, Python or DuckDB in their own shell (cd proj && Rscript -e 'mean(1:3)')"), "{summary}");
    assert!(summary.contains("Outside Corral: 3 data files the agents opened themselves") && !summary.contains("! "), "{summary}");

    // In a sensitive project the user hears it at the end of the turn.
    corral(&home, &["profile", "sensitive", "--project", &proj.to_string_lossy()], "");
    lines.push(typed("And the visits?"));
    lines.push(bash("t7", "head data/visits.csv"));
    std::fs::write(&transcript, lines.join("\n") + "\n").unwrap();
    let out = corral(&home, &["_turn-review", "claude"], &input(false));
    let said = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(said.contains("systemMessage") && said.contains("! In this sensitive project the agent opened data files itself (data/visits.csv)"), "{said}");
    let rec = outside(&home);
    assert!(rec.len() == 5 && rec[4].contains(r#""sensitive":true"#), "{rec:#?}");
    let _ = std::fs::remove_dir_all(&home);
}
