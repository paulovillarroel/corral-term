//! The audit log itself: each line written whole, even when several processes write at
//! once (consoles, agents, the end-of-turn hook), the cut of old lines losing none of the
//! new ones, and a line that couldn't be written shown by `corral doctor`. With an empty
//! home and no herdr, `corral eval` can't run its code and still writes its line, which is
//! all these tests need.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn empty_home(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("corral-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join(".config/corral")).unwrap();
    std::fs::create_dir_all(dir.join(".local/state/corral")).unwrap();
    std::fs::write(dir.join(".config/corral/config.json"), r#"{"update_check":"off","telemetry":"off"}"#).unwrap();
    dir
}

fn corral(home: &Path, args: &[&str]) -> Output {
    // Your own runtime and temporary folders, where a note that the state folder can't
    // take goes: the test's own, inside its home.
    let runtime = home.join("runtime");
    let _ = std::fs::create_dir_all(&runtime);
    Command::new(env!("CARGO_BIN_EXE_corral"))
        .args(args)
        .env_clear()
        .env("HOME", home)
        .env("PATH", "/usr/bin:/bin")
        .env("CORRAL_LANG", "en")
        .env("XDG_RUNTIME_DIR", &runtime)
        .env("TMPDIR", &runtime)
        .output()
        .unwrap()
}

/// When herdr doesn't answer, code without `--lang` keeps to the console last in view in its
/// workspace, whatever a layout would start with; with none known, to that.
#[test]
fn code_without_a_language_keeps_to_the_last_console_when_herdr_doesnt_answer() {
    let home = empty_home("lang-no-herdr");
    let (state, config) = (home.join(".local/state/corral"), home.join(".config/corral"));
    std::fs::create_dir_all(&state).unwrap();
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(config.join("config.json"), r#"{"start":"python"}"#).unwrap();
    std::fs::write(state.join("layout.json"), r#"{"w1":{"active":"r"}}"#).unwrap();
    for (workspace, lang) in [("w1", "r"), ("w2", "python")] {
        let out = Command::new(env!("CARGO_BIN_EXE_corral")).args(["eval", "1 + 1"]).env_clear().env("HOME", &home).env("PATH", "/usr/bin:/bin")
            .env("HERDR_WORKSPACE_ID", workspace).env("HERDR_SOCKET_PATH", home.join("none.sock")).output().unwrap();
        assert_eq!(out.status.code(), Some(1), "{}", String::from_utf8_lossy(&out.stderr));
        let log = std::fs::read_to_string(state.join("audit.jsonl")).unwrap();
        let last = log.lines().last().unwrap();
        assert!(last.contains(&format!(r#""lang":"{lang}""#)) && last.contains("herdr not reachable"), "{workspace}: {last}");
    }
}

fn doctor_row(home: &Path) -> String {
    let out = String::from_utf8_lossy(&corral(home, &["doctor"]).stdout).to_string();
    out.lines().find(|l| l.contains("audit log")).unwrap_or_else(|| panic!("no audit log row in:\n{out}")).to_string()
}

fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let start = std::time::Instant::now();
    while !done() {
        assert!(start.elapsed() < std::time::Duration::from_secs(20), "timed out waiting for {what}");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// Many processes writing at once, while the first of them cuts the lines older than the
/// log keeps: every new line is there, once and whole, and the old one is gone. The log
/// starts with 20,000 recent lines, so that the cut takes long enough for a line written
/// meanwhile to be lost without the lock; and each new line is long, so that one written
/// in two pieces would end up glued to another.
#[test]
fn lines_written_at_once_stay_whole_and_the_cut_loses_none() {
    let home = empty_home("audit-at-once");
    let log = home.join(".local/state/corral/audit.jsonl");
    for round in 0..3 {
        // A line from long ago, so that the next line written cuts it, and then recent ones.
        let mut seed = String::from("{\"time\":\"2000-01-01 00:00:00\",\"decision\":\"old\"}\n");
        for k in 0..20_000 {
            seed.push_str(&format!("{{\"time\":\"2099-01-01 00:00:00\",\"decision\":\"kept\",\"n\":{k}}}\n"));
        }
        std::fs::write(&log, seed).unwrap();
        let (writers, each) = (12, 10);
        let threads: Vec<_> = (0..writers).map(|w| {
            let home = home.clone();
            std::thread::spawn(move || {
                for i in 0..each {
                    // Long enough that a line written in pieces would show it.
                    let code = format!("cat('{w}-{i}') # {}", "x".repeat(20_000));
                    corral(&home, &["eval", &code]);
                }
            })
        }).collect();
        for t in threads {
            t.join().unwrap();
        }
        let text = std::fs::read_to_string(&log).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert!(!text.contains("\"old\""), "round {round}: the old line wasn't cut");
        for l in &lines {
            assert!(l.starts_with('{') && l.ends_with('}') && l.matches("\"time\":").count() == 1, "round {round}: a line not whole ({} bytes, {} times, ends …{}): {}…", l.len(), l.matches("\"time\":").count(), &l[l.len().saturating_sub(120)..], &l[..l.len().min(120)]);
        }
        for w in 0..writers {
            for i in 0..each {
                let mark = format!("cat('{w}-{i}')");
                let found = lines.iter().filter(|l| l.contains(&mark)).count();
                assert_eq!(found, 1, "round {round}: {mark} is there {found} times, of {} lines", lines.len());
            }
        }
        assert_eq!(lines.len(), writers * each + 20_000, "round {round}");
    }
    let _ = std::fs::remove_dir_all(&home);
}

/// A line that can't be written doesn't stop the request, and `corral doctor` says how
/// many were lost, since when and why; once lines go in again, it says so for a week.
#[test]
fn a_line_that_cant_be_written_shows_in_doctor() {
    let home = empty_home("audit-unwritable");
    let log = home.join(".local/state/corral/audit.jsonl");
    let doctor_row = || doctor_row(&home);
    assert!(doctor_row().starts_with('✓'), "{}", doctor_row());

    // A folder where the log goes: nothing can be appended to it, as with a full disk or
    // a log made read-only, and it stays so whoever runs the test.
    std::fs::create_dir_all(&log).unwrap();
    // Before a line is lost, doctor already sees the log can't be written.
    let row = doctor_row();
    assert!(row.starts_with('✗') && row.contains("can't be written: Is a directory"), "{row}");
    for code in ["cat(1)", "cat(2)"] {
        let out = corral(&home, &["eval", code]);
        assert!(String::from_utf8_lossy(&out.stdout).len() + String::from_utf8_lossy(&out.stderr).len() > 0, "the request still answers");
    }
    let row = doctor_row();
    let year = |row: &str, after: &str| row.split(after).nth(1).is_some_and(|rest| rest.trim_start().starts_with("20"));
    assert!(row.starts_with('✗') && row.contains("2 lines couldn't be written since") && year(&row, "since") && row.contains("Is a directory"), "{row}");

    std::fs::remove_dir(&log).unwrap();
    corral(&home, &["eval", "cat(3)"]);
    assert!(std::fs::read_to_string(&log).unwrap().contains("cat(3)"));
    let row = doctor_row();
    assert!(row.starts_with('!') && row.contains("2 lines couldn't be written between") && year(&row, "between") && row.contains("written again since"), "{row}");

    // The copy failing as well: both, with the copy's ✗.
    std::fs::write(home.join(".config/corral/config.json"), r#"{"update_check":"off","telemetry":"off","audit_forward":"echo refused >&2; exit 3"}"#).unwrap();
    corral(&home, &["eval", "cat(4)"]);
    let state = home.join(".local/state/corral/audit-forward.json");
    wait_for("the copy's failure", || std::fs::read_to_string(&state).unwrap_or_default().contains("\"failed\":"));
    let row = doctor_row();
    assert!(row.starts_with('✗') && row.contains("2 lines couldn't be written between") && row.contains("refused"), "{row}");
    let _ = std::fs::remove_dir_all(&home);
}

/// When the state folder can't take the note either (as with a full disk), it goes to
/// your own runtime folder, and doctor still shows the lost lines once things are fixed.
#[test]
fn the_note_survives_a_state_folder_that_cant_take_it() {
    let home = empty_home("audit-note-fallback");
    let state = home.join(".local/state/corral");
    let (log, note) = (state.join("audit.jsonl"), state.join("audit-write.json"));
    std::fs::create_dir_all(&log).unwrap();
    std::fs::create_dir_all(&note).unwrap();
    corral(&home, &["eval", "cat(1)"]);
    let fallback = home.join("runtime/corral-audit-write.json");
    assert!(std::fs::read_to_string(&fallback).unwrap_or_default().contains("\"lost\":1"), "no note in the runtime folder");
    let row = doctor_row(&home);
    assert!(row.starts_with('✗') && row.contains("1 line couldn't be written since"), "{row}");

    // The log first: writing works again while the note's place still can't be written,
    // so the note says so where it is, in the runtime folder.
    std::fs::remove_dir(&log).unwrap();
    corral(&home, &["eval", "cat(2)"]);
    assert!(std::fs::read_to_string(&fallback).unwrap_or_default().contains("ok_again"), "{}", std::fs::read_to_string(&fallback).unwrap_or_default());
    // Then the note's place: the next line moves the note back, as it is.
    std::fs::remove_dir(&note).unwrap();
    corral(&home, &["eval", "cat(3)"]);
    assert!(std::fs::read_to_string(&note).unwrap_or_default().contains("ok_again"), "the note moves back to the state folder");
    assert!(!fallback.exists(), "and leaves the runtime folder");
    assert!(doctor_row(&home).starts_with('!'), "{}", doctor_row(&home));
    let _ = std::fs::remove_dir_all(&home);
}

/// No log yet, and nowhere to make one: doctor says so before the first line is lost.
#[test]
fn doctor_sees_a_log_that_cant_be_made() {
    let home = empty_home("audit-cant-make");
    let state = home.join(".local/state/corral");
    std::fs::remove_dir_all(&state).unwrap();
    std::fs::write(&state, "not a folder").unwrap();
    let row = doctor_row(&home);
    assert!(row.starts_with('✗') && row.contains("can't be written") && row.contains("isn't a folder"), "{row}");
    let _ = std::fs::remove_dir_all(&home);
}

/// A lock that can't be taken (its file can't be opened) doesn't lose the line: it goes
/// in, and only the cut of old lines waits.
#[test]
fn without_the_lock_the_line_goes_in_and_the_cut_waits() {
    let home = empty_home("audit-no-lock");
    let state = home.join(".local/state/corral");
    std::fs::create_dir_all(state.join("audit.lock")).unwrap();
    std::fs::write(state.join("audit.jsonl"), "{\"time\":\"2000-01-01 00:00:00\",\"decision\":\"old\"}\n").unwrap();
    corral(&home, &["eval", "cat('kept')"]);
    let text = std::fs::read_to_string(state.join("audit.jsonl")).unwrap();
    assert!(text.contains("cat('kept')") && text.contains("\"old\""), "{text}");
    let _ = std::fs::remove_dir_all(&home);
}

/// A week after writing worked again, doctor stops showing the lost lines, even when no
/// line was written since to clear the note.
#[test]
fn the_lost_lines_stop_showing_a_week_later() {
    let home = empty_home("audit-note-week");
    let note = home.join(".local/state/corral/audit-write.json");
    std::fs::write(&note, r#"{"since":"2000-01-01 10:00:00","lost":3,"last":"2000-01-01 10:05:00","error":"No space left on device (os error 28)","ok_again":"2000-01-01 11:00:00"}"#).unwrap();
    let row = doctor_row(&home);
    assert!(row.starts_with('✓') && !row.contains("couldn't be written"), "{row}");
    let _ = std::fs::remove_dir_all(&home);
}
