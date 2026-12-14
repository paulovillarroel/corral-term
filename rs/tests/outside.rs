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
    assert!(summary.contains("Outside Corral: 1 commands of the agents' ran R, Python, DuckDB or a SQL client in their own shell (cd proj && Rscript -e 'mean(1:3)')"), "{summary}");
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

fn interrupted() -> String {
    r#"{"type":"user","message":{"role":"user","content":[{"type":"text","text":"[Request interrupted by user for tool use]"}]}}"#.to_string()
}

/// A turn the user interrupted ends without the hook; its calls are recorded when the next
/// turn ends, marked as an earlier turn's. A line still being written waits for the next read.
#[test]
fn an_interrupted_turn_s_calls_are_recorded_with_the_next_turn() {
    let home = empty_home("outside-interrupted");
    let proj = home.join("proj");
    let transcript = home.join("transcript.jsonl");
    let input = format!(r#"{{"session_id":"s","transcript_path":"{}","cwd":"{}","stop_hook_active":false}}"#,
                        transcript.display(), proj.display());
    let mut lines = vec![typed("First question"), bash("t1", "head data/a.csv")];
    std::fs::write(&transcript, lines.join("\n") + "\n").unwrap();
    corral(&home, &["_turn-review", "claude"], &input);
    assert_eq!(outside(&home).len(), 1);

    // The user interrupts the next turn (no hook), then asks again; the hook reads the
    // transcript while its last line is still being written.
    lines.extend([typed("Second question"), bash("t2", "Rscript -e 'summary(1)'"), interrupted(),
                  typed("Third question"), bash("t3", "cat data/b.csv")]);
    let partial = bash("t4", "head data/c.csv");
    std::fs::write(&transcript, lines.join("\n") + "\n" + &partial[..partial.len() / 2]).unwrap();
    corral(&home, &["_turn-review", "claude"], &input);
    let rec = outside(&home);
    assert_eq!(rec.len(), 3, "{rec:#?}");
    assert!(rec[1].contains(r#""call":"t2""#) && rec[1].contains(r#""earlier_turn":true"#), "{}", rec[1]);
    assert!(rec[2].contains(r#""call":"t3""#) && !rec[2].contains("earlier_turn"), "{}", rec[2]);

    // The line is finished by the next read, and the calls read before aren't read again.
    lines.push(partial);
    std::fs::write(&transcript, lines.join("\n") + "\n").unwrap();
    corral(&home, &["_turn-review", "claude"], &input);
    let rec = outside(&home);
    assert_eq!(rec.len(), 4, "{rec:#?}");
    assert!(rec[3].contains(r#""call":"t4""#), "{}", rec[3]);

    // A transcript that starts over (shorter than where Corral left off): its last turn.
    std::fs::write(&transcript, [typed("New start"), bash("t9", "head data/z.csv")].join("\n") + "\n").unwrap();
    corral(&home, &["_turn-review", "claude"], &input);
    let rec = outside(&home);
    assert!(rec.len() == 5 && rec[4].contains(r#""call":"t9""#), "{rec:#?}");
    let _ = std::fs::remove_dir_all(&home);
}

/// Claude Code keeps each subagent's calls in a transcript of its own, next to the
/// session's: those that changed since Corral last read the session are recorded, named
/// by the subagent, and a subagent still running is read again from where Corral left off.
#[test]
fn a_subagent_s_calls_are_recorded() {
    let home = empty_home("outside-subagents");
    let proj = home.join("proj");
    let transcript = home.join("sessions/s1.jsonl");
    let subagents = home.join("sessions/s1/subagents");
    std::fs::create_dir_all(&subagents).unwrap();
    let input = format!(r#"{{"session_id":"s1","transcript_path":"{}","cwd":"{}","stop_hook_active":false}}"#,
                        transcript.display(), proj.display());
    let prompt = |text: &str| format!(r#"{{"isSidechain":true,"type":"user","message":{{"role":"user","content":"{text}"}}}}"#);
    // A subagent of a session from long ago, and one of this turn.
    let old = subagents.join("agent-old1.jsonl");
    std::fs::write(&old, [prompt("Old task"), bash("o1", "head data/old.csv")].join("\n") + "\n").unwrap();
    let hours_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(2 * 3600);
    std::fs::File::options().write(true).open(&old).unwrap().set_modified(hours_ago).unwrap();
    let mut sub = vec![prompt("Profile the visits"), bash("a1", "python3 -c 'import pandas'"), bash("a2", "head -3 data/visits.csv")];
    std::fs::write(subagents.join("agent-abc.jsonl"), sub.join("\n") + "\n").unwrap();
    std::fs::write(subagents.join("agent-abc.meta.json"), r#"{"agentType":"Explore"}"#).unwrap();
    let mut lines = vec![typed("Look at the visits"), bash("t1", "head data/a.csv")];
    std::fs::write(&transcript, lines.join("\n") + "\n").unwrap();
    corral(&home, &["_turn-review", "claude"], &input);
    let rec = outside(&home);
    assert_eq!(rec.len(), 3, "{rec:#?}");
    assert!(rec[0].contains(r#""call":"t1""#) && !rec[0].contains("subagent"), "{}", rec[0]);
    assert!(rec[1].contains(r#""call":"a1""#) && rec[1].contains(r#""subagent":"abc""#) && rec[1].contains(r#""runs":["python3"]"#), "{}", rec[1]);
    assert!(rec[2].contains(r#""call":"a2""#) && rec[2].contains(r#""reads":["data/visits.csv"]"#), "{}", rec[2]);

    // The next turn: the subagent went on in the background, and another one started.
    sub.push(bash("a3", "duckdb -c 'select 1'"));
    std::fs::write(subagents.join("agent-abc.jsonl"), sub.join("\n") + "\n").unwrap();
    std::fs::write(subagents.join("agent-def.jsonl"), [prompt("Check the ages"), bash("d1", "cat data/ages.csv")].join("\n") + "\n").unwrap();
    lines.extend([typed("And the ages?"), bash("t2", "git status")]);
    std::fs::write(&transcript, lines.join("\n") + "\n").unwrap();
    corral(&home, &["_turn-review", "claude"], &input);
    let rec = outside(&home);
    let calls: Vec<&str> = rec.iter().filter_map(|r| r.split(r#""call":""#).nth(1)?.split('"').next()).collect();
    assert_eq!(calls, ["t1", "a1", "a2", "a3", "d1"], "{rec:#?}");
    assert!(rec[4].contains(r#""subagent":"def""#), "{}", rec[4]);
    let _ = std::fs::remove_dir_all(&home);
}

/// A call whose line couldn't be written is read again at the next turn, once the log can
/// be written, and the calls that did go in aren't written twice.
#[test]
fn a_call_that_couldn_t_be_written_is_read_again() {
    let home = empty_home("outside-unwritten");
    let proj = home.join("proj");
    let transcript = home.join("transcript.jsonl");
    let input = format!(r#"{{"session_id":"s","transcript_path":"{}","cwd":"{}","stop_hook_active":false}}"#,
                        transcript.display(), proj.display());
    let mut lines = vec![typed("First question"), bash("t1", "head data/a.csv")];
    std::fs::write(&transcript, lines.join("\n") + "\n").unwrap();
    corral(&home, &["_turn-review", "claude"], &input);
    // The log can't be written (a folder where it goes) while the next turn ends.
    let log = home.join(".local/state/corral/audit.jsonl");
    let kept = std::fs::read_to_string(&log).unwrap();
    std::fs::remove_file(&log).unwrap();
    std::fs::create_dir(&log).unwrap();
    lines.extend([typed("Second question"), bash("t2", "Rscript -e 'mean(1)'")]);
    std::fs::write(&transcript, lines.join("\n") + "\n").unwrap();
    corral(&home, &["_turn-review", "claude"], &input);
    std::fs::remove_dir(&log).unwrap();
    std::fs::write(&log, kept).unwrap();
    lines.extend([typed("Third question"), bash("t3", "cat data/b.csv")]);
    std::fs::write(&transcript, lines.join("\n") + "\n").unwrap();
    corral(&home, &["_turn-review", "claude"], &input);
    let calls: Vec<String> = outside(&home).iter().filter_map(|r| Some(r.split(r#""call":""#).nth(1)?.split('"').next()?.to_string())).collect();
    assert_eq!(calls, ["t1", "t2", "t3"]);
    let _ = std::fs::remove_dir_all(&home);
}

/// The first read of a transcript whose lines couldn't be written: the next turn reads
/// those calls again, from the user's message they followed.
#[test]
fn a_first_read_that_couldn_t_be_written_is_read_again() {
    let home = empty_home("outside-first-unwritten");
    let proj = home.join("proj");
    let transcript = home.join("transcript.jsonl");
    let input = format!(r#"{{"session_id":"s","transcript_path":"{}","cwd":"{}","stop_hook_active":false}}"#,
                        transcript.display(), proj.display());
    let log = home.join(".local/state/corral/audit.jsonl");
    std::fs::create_dir_all(&log).unwrap();
    let mut lines = vec![typed("First question"), bash("t1", "head data/a.csv")];
    std::fs::write(&transcript, lines.join("\n") + "\n").unwrap();
    corral(&home, &["_turn-review", "claude"], &input);
    std::fs::remove_dir(&log).unwrap();
    lines.extend([typed("Second question"), bash("t2", "cat data/b.csv")]);
    std::fs::write(&transcript, lines.join("\n") + "\n").unwrap();
    corral(&home, &["_turn-review", "claude"], &input);
    let rec = outside(&home);
    assert_eq!(rec.len(), 2, "{rec:#?}");
    assert!(rec[0].contains(r#""call":"t1""#) && rec[0].contains(r#""earlier_turn":true"#), "{}", rec[0]);
    assert!(rec[1].contains(r#""call":"t2""#), "{}", rec[1]);
    let _ = std::fs::remove_dir_all(&home);
}

/// When the subagents' folder can't be looked at, the next turn looks for them from the
/// same time: a subagent that changed before then still counts.
#[test]
fn subagents_that_couldn_t_be_looked_at_are_looked_for_again() {
    let home = empty_home("outside-subagents-unlooked");
    let proj = home.join("proj");
    let transcript = home.join("sessions/s1.jsonl");
    let subagents = home.join("sessions/s1/subagents");
    std::fs::create_dir_all(subagents.parent().unwrap()).unwrap();
    // Something that isn't a folder where the subagents go.
    std::fs::write(&subagents, "").unwrap();
    let input = format!(r#"{{"session_id":"s1","transcript_path":"{}","cwd":"{}","stop_hook_active":false}}"#,
                        transcript.display(), proj.display());
    let mut lines = vec![typed("Look at the visits"), bash("t1", "head data/a.csv")];
    std::fs::write(&transcript, lines.join("\n") + "\n").unwrap();
    corral(&home, &["_turn-review", "claude"], &input);
    // Then the folder, with a subagent that changed ten minutes ago, before that turn ended.
    std::fs::remove_file(&subagents).unwrap();
    std::fs::create_dir_all(&subagents).unwrap();
    let sub = subagents.join("agent-abc.jsonl");
    std::fs::write(&sub, [r#"{"isSidechain":true,"type":"user","message":{"role":"user","content":"Profile"}}"#.to_string(),
                          bash("a1", "head data/visits.csv")].join("\n") + "\n").unwrap();
    let ten_minutes_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(600);
    std::fs::File::options().write(true).open(&sub).unwrap().set_modified(ten_minutes_ago).unwrap();
    lines.extend([typed("And now?"), bash("t2", "git status")]);
    std::fs::write(&transcript, lines.join("\n") + "\n").unwrap();
    corral(&home, &["_turn-review", "claude"], &input);
    let rec = outside(&home);
    assert!(rec.len() == 2 && rec[1].contains(r#""call":"a1""#) && rec[1].contains(r#""subagent":"abc""#), "{rec:#?}");
    let _ = std::fs::remove_dir_all(&home);
}

/// A tool call of the agent's own write tools, in Claude Code's transcript.
fn tool(id: &str, name: &str, path: &Path) -> String {
    format!(r#"{{"type":"assistant","message":{{"content":[{{"type":"tool_use","id":"{id}","name":"{name}","input":{{"file_path":"{}","content":"a,b"}}}}]}}}}"#,
            path.display())
}

/// A file's SHA-256, by sha256sum, or shasum on a Mac without it.
fn sha256(path: &Path) -> String {
    let out = Command::new("sha256sum").arg(path).output()
        .or_else(|_| Command::new("shasum").args(["-a", "256"]).arg(path).output()).unwrap();
    String::from_utf8_lossy(&out.stdout).split_whitespace().next().unwrap().to_string()
}

/// The script files the agent ran are kept as they were when the turn ended, each once by
/// its SHA-256, found where they ran (its `cd`, the variables it set); the line says when
/// the agent changed one after it ran, or that it was gone. The data files it wrote or
/// deleted itself, with its own tools or in its shell, are named, and a SQL client's
/// query counts as running analysis.
#[test]
fn scripts_the_agent_ran_are_kept_and_the_data_files_it_changed_named() {
    let home = empty_home("outside-scripts");
    let proj = home.join("proj");
    std::fs::write(home.join(".config/corral/config.json"), r#"{"update_check":"off","telemetry":"off","turn_review":"off","audit_days":7}"#).unwrap();
    std::fs::create_dir_all(proj.join("analysis")).unwrap();
    std::fs::create_dir_all(home.join("s")).unwrap();
    let fit = proj.join("analysis/fit.R");
    std::fs::write(&fit, "x <- 1\nprint(x)\n").unwrap();
    let clean = home.join("s/clean.py");
    std::fs::write(&clean, "print('hi')\n").unwrap();
    // A copy no line named in more days than the log keeps.
    let kept = home.join(".local/state/corral/scripts");
    std::fs::create_dir_all(&kept).unwrap();
    let stale = kept.join("0000.R");
    std::fs::write(&stale, "old\n").unwrap();
    std::fs::File::options().write(true).open(&stale).unwrap()
        .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(10 * 86_400)).unwrap();

    let transcript = home.join("transcript.jsonl");
    let mut lines = vec![
        typed("Fit it"),
        tool("w1", "Write", &proj.join("data/made.csv")),
        bash("b1", "cd analysis && Rscript fit.R"),
        bash("b2", &format!("S={}/s; python3 $S/clean.py > results/out.csv", home.display())),
        tool("e1", "Edit", &clean),
        bash("b3", "rm data/old.csv"),
        bash("b4", "Rscript gone.R"),
        bash("b5", "psql -d db -c 'select count(*) from visits'"),
        bash("b6", "cat <<'EOF' > data/rows.csv\nid,age\n1,40\nEOF"),
    ];
    std::fs::write(&transcript, lines.join("\n") + "\n").unwrap();
    let input = format!(r#"{{"session_id":"s","transcript_path":"{}","cwd":"{}","stop_hook_active":false}}"#, transcript.display(), proj.display());
    corral(&home, &["_turn-review", "claude"], &input);
    let rec = outside(&home);
    assert_eq!(rec.len(), 7, "the edit of a script isn't a line of its own: {rec:#?}");
    let (sha_fit, sha_clean) = (sha256(&fit), sha256(&clean));
    assert!(rec[0].contains(r#""call":"w1""#) && rec[0].contains(r#""lang":"write""#)
            && rec[0].contains(&format!(r#""writes":["{}"]"#, proj.join("data/made.csv").display())) && !rec[0].contains("a,b"), "{}", rec[0]);
    assert!(rec[1].contains(&format!(r#""scripts":[{{"path":"analysis/fit.R","sha256":"{sha_fit}","bytes":16,"with":"Rscript"}}]"#)), "{}", rec[1]);
    assert!(rec[2].contains(&format!(r#""scripts":[{{"path":"~/s/clean.py","sha256":"{sha_clean}","bytes":12,"with":"python3","edited_after":true}}]"#))
            && rec[2].contains(r#""writes":["results/out.csv"]"#), "{}", rec[2]);
    // A command that only wrote or deleted: the files' names, not the command or its rows.
    assert!(rec[3].contains(r#""code":"data/old.csv""#) && rec[3].contains(r#""removes":["data/old.csv"]"#), "{}", rec[3]);
    assert!(rec[4].contains(r#""scripts":[{"path":"gone.R","missing":true,"with":"Rscript"}]"#), "{}", rec[4]);
    assert!(rec[5].contains(r#""runs":["psql"]"#), "{}", rec[5]);
    assert!(rec[6].contains(r#""code":"data/rows.csv""#) && !rec[6].contains("1,40"), "{}", rec[6]);
    assert_eq!(std::fs::read_to_string(kept.join(format!("{sha_fit}.R"))).unwrap(), "x <- 1\nprint(x)\n");
    assert_eq!(std::fs::read_to_string(kept.join(format!("{sha_clean}.py"))).unwrap(), "print('hi')\n");
    assert!(!stale.exists(), "a copy older than audit_days is let go");

    let summary = String::from_utf8_lossy(&corral(&home, &["audit", "--summary", "--today"], "").stdout).to_string();
    assert!(summary.contains("Outside Corral: 2 script files they ran are kept as they were: corral audit --script"), "{summary}");
    assert!(summary.contains("Outside Corral: 4 data files the agents wrote or deleted themselves"), "{summary}");
    let script = String::from_utf8_lossy(&corral(&home, &["audit", "--script", "--today"], "").stdout).to_string();
    assert!(script.contains("outside Corral, in a process of its own: Rscript analysis/fit.R")
            && script.contains(&format!("# As it was when the turn ended: ~/.local/state/corral/scripts/{sha_fit}.R"))
            && script.contains("Rscript gone.R\n# It wasn't there when the turn ended: no copy kept."), "{script}");
    let script = String::from_utf8_lossy(&corral(&home, &["audit", "--script", "--today", "--lang", "python"], "").stdout).to_string();
    assert!(script.contains("python3 ~/s/clean.py") && script.contains("# The agent changed it after it ran: the copy may not be what ran."), "{script}");

    // The same script run again is kept once; changed, it is kept again.
    lines.push(typed("Again"));
    lines.push(bash("b7", "cd analysis && Rscript fit.R"));
    std::fs::write(&transcript, lines.join("\n") + "\n").unwrap();
    corral(&home, &["_turn-review", "claude"], &input);
    let copies = |ext: &str| std::fs::read_dir(&kept).unwrap().flatten().filter(|e| e.path().extension().is_some_and(|x| x == ext)).count();
    assert_eq!(copies("R"), 1);
    std::fs::write(&fit, "x <- 2\nprint(x)\n").unwrap();
    lines.push(typed("Once more"));
    lines.push(bash("b8", "cd analysis && Rscript fit.R"));
    std::fs::write(&transcript, lines.join("\n") + "\n").unwrap();
    corral(&home, &["_turn-review", "claude"], &input);
    assert_eq!(copies("R"), 2);

    // A copy past audit_days goes on a turn that keeps none, too; the script says so.
    std::fs::File::options().write(true).open(kept.join(format!("{sha_clean}.py"))).unwrap()
        .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(10 * 86_400)).unwrap();
    lines.push(typed("Just look"));
    lines.push(bash("b9", "head data/rows.csv"));
    std::fs::write(&transcript, lines.join("\n") + "\n").unwrap();
    corral(&home, &["_turn-review", "claude"], &input);
    assert_eq!(copies("py"), 0);
    let script = String::from_utf8_lossy(&corral(&home, &["audit", "--script", "--today", "--lang", "python"], "").stdout).to_string();
    assert!(script.contains(&format!("# Its copy is no longer kept (audit_days); its SHA-256: {sha_clean}")), "{script}");
    let _ = std::fs::remove_dir_all(&home);
}

/// The turn review reads what the agent ran in its own shell: a script that does more than
/// look sends the turn to review with no corral eval in it, and the brief has the command
/// and the script as kept, numbered; code given to the command that only looks doesn't.
#[test]
fn the_turn_review_reads_what_the_agent_ran_in_its_own_shell() {
    let home = empty_home("outside-review");
    let proj = home.join("proj");
    let briefs = home.join("briefs");
    std::fs::create_dir_all(&briefs).unwrap();
    std::fs::write(home.join("reviewer.sh"), format!(r#"n=$(ls {b} | wc -l); cat > {b}/brief-$((n + 1)).txt
cat <<JSON
{{"decisions":[{{"decision":"subset(age > 18)","lines":"shell 1, fit.R, line 2","verdict":"wrong","why":"it leaves out those aged 18","check":""}}],"summary":"not as it is"}}
JSON
"#, b = briefs.display())).unwrap();
    std::fs::write(home.join(".config/corral/config.json"), format!(r#"{{"update_check":"off","telemetry":"off","review_agent":"sh {}"}}"#,
                                                                    home.join("reviewer.sh").display())).unwrap();
    std::fs::write(proj.join("fit.R"), "d <- read.csv('data/patients.csv')\nadults <- subset(d, age > 18)\nmean(adults$hypertension)\n").unwrap();
    let transcript = home.join("transcript.jsonl");
    let input = format!(r#"{{"session_id":"s","transcript_path":"{}","cwd":"{}","stop_hook_active":false}}"#, transcript.display(), proj.display());
    let briefs_n = || std::fs::read_dir(&briefs).unwrap().count();

    // Code given to python3 that only looks at a file: no review.
    let mut lines = vec![typed("What is in the output?"), bash("t1", "python3 -c \"import json; print(json.load(open('out.json')))\"")];
    std::fs::write(&transcript, lines.join("\n") + "\n").unwrap();
    assert_eq!(String::from_utf8_lossy(&corral(&home, &["_turn-review", "claude"], &input).stdout).trim(), "");
    assert_eq!(briefs_n(), 0);

    // A script that filters and computes: reviewed, and the agent hears the concern.
    lines.push(typed("Share of adults with hypertension?"));
    lines.push(bash("t2", "Rscript fit.R"));
    std::fs::write(&transcript, lines.join("\n") + "\n").unwrap();
    let said = String::from_utf8_lossy(&corral(&home, &["_turn-review", "claude"], &input).stdout).to_string();
    assert!(said.contains(r#""decision":"block""#) && said.contains("it leaves out those aged 18"), "{said}");
    assert_eq!(briefs_n(), 1);
    let brief = std::fs::read_to_string(briefs.join("brief-1.txt")).unwrap();
    assert!(brief.contains("Share of adults with hypertension?") && brief.contains("The agent ran no code in the user's live session"), "{brief}");
    assert!(brief.contains("## Shell 1\n\n```sh\nRscript fit.R\n```") && brief.contains("### fit.R\n\n```r\n") && brief.contains("2 | adults <- subset(d, age > 18)"), "{brief}");
    assert!(!brief.contains("json.load"), "the last turn's command isn't in it: {brief}");
    let audit = std::fs::read_to_string(home.join(".local/state/corral/audit.jsonl")).unwrap();
    assert!(audit.lines().any(|l| l.contains(r#""lang":"turn""#) && l.contains(r#""shell":1"#) && l.contains(r#""outcome":"concerns""#)), "{audit}");

    // With the project's console open, a turn whose agent moved to its scratch folder is
    // still the project's: the concern raised before reaches the reviewer.
    let session = home.join(".local/state/corral/sessions/w1-p3-1");
    std::fs::create_dir_all(&session).unwrap();
    std::fs::write(session.join("meta.json"), format!(r#"{{"id":"w1-p3-1","pid":{},"pane_id":"w1:p3","started_in":"{}","started":1}}"#,
                                                     std::process::id(), proj.display())).unwrap();
    let scratch = home.join("scratch");
    std::fs::create_dir_all(&scratch).unwrap();
    let moved = format!(r#"{{"session_id":"s","transcript_path":"{}","cwd":"{}","stop_hook_active":false}}"#, transcript.display(), scratch.display());
    // A later turn: the earlier review's time is before this one's.
    std::thread::sleep(std::time::Duration::from_millis(1100));
    lines.push(typed("And now?"));
    lines.push(bash("t3", &format!("Rscript {}", proj.join("fit.R").display())));
    std::fs::write(&transcript, lines.join("\n") + "\n").unwrap();
    corral(&home, &["_turn-review", "claude"], &moved);
    assert_eq!(briefs_n(), 2);
    let brief = std::fs::read_to_string(briefs.join("brief-2.txt")).unwrap();
    assert!(brief.contains("# Raised before in this project") && brief.contains("it leaves out those aged 18"), "{brief}");
    let audit = std::fs::read_to_string(home.join(".local/state/corral/audit.jsonl")).unwrap();
    let last = audit.lines().rfind(|l| l.contains(r#""lang":"turn""#)).unwrap();
    assert!(last.contains(r#""project":"~/proj""#), "{last}");
    let _ = std::fs::remove_dir_all(&home);
}
