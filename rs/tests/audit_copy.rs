//! The audit log's copy (`corral config audit_forward`): each new line also goes to a
//! command, whole or as its fingerprint, and the request doesn't wait for it; a copy that
//! fails is noted for `corral doctor`. With an empty home and no herdr, `corral eval` can't
//! run its code and still writes its line in the log, which is all these tests need.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant};

fn empty_home(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("corral-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join(".config/corral")).unwrap();
    dir
}

fn corral(home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_corral"))
        .args(args)
        .env_clear()
        .env("HOME", home)
        .env("PATH", "/usr/bin:/bin")
        .env("CORRAL_LANG", "en")
        .output()
        .unwrap()
}

/// Corral's settings, written as a file: a shell without a terminal counts as an agent,
/// and `corral config` would ask before changing the copy.
fn settings(home: &Path, forward: &str, content: &str) {
    let json = format!(r#"{{"audit_forward":{},"audit_forward_content":"{content}","update_check":"off","telemetry":"off"}}"#, quoted(forward));
    std::fs::write(home.join(".config/corral/config.json"), json).unwrap();
}

fn quoted(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(20), "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn each_new_line_goes_to_the_copy_whole_or_as_its_fingerprint() {
    let home = empty_home("audit-copy");
    let (log, copy) = (home.join(".local/state/corral/audit.jsonl"), home.join("copy.jsonl"));
    settings(&home, &format!("cat >> '{}'", copy.display()), "line");
    corral(&home, &["eval", "cat('first')"]);
    wait_for("the first copy", || read(&copy).lines().count() == 1);
    assert!(read(&log).contains("cat('first')"), "{}", read(&log));
    assert_eq!(read(&copy), read(&log), "the copy has the line as the log has it");

    settings(&home, &format!("cat >> '{}'", copy.display()), "digest");
    corral(&home, &["eval", "cat('second')"]);
    wait_for("the second copy", || read(&copy).lines().count() == 2);
    let fingerprint = read(&copy).lines().last().unwrap().to_string();
    assert!(!fingerprint.contains("second"), "a fingerprint holds none of the code: {fingerprint}");
    let digests = String::from_utf8_lossy(&corral(&home, &["audit", "--digests"]).stdout).to_string();
    assert_eq!(digests.lines().count(), 2, "{digests}");
    assert_eq!(digests.lines().last(), Some(fingerprint.as_str()), "--digests lists what the copy got");
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn the_request_doesnt_wait_and_a_failed_copy_is_noted() {
    let home = empty_home("audit-copy-fails");
    let state = home.join(".local/state/corral/audit-forward.json");
    // A copy that takes seconds: the request is done long before.
    settings(&home, "sleep 3", "line");
    let start = Instant::now();
    corral(&home, &["eval", "cat(1)"]);
    assert!(start.elapsed() < Duration::from_millis(1500), "the request waited for its copy: {:?}", start.elapsed());
    wait_for("the slow copy to be noted", || read(&state).contains(r#""ok":"#));

    settings(&home, "echo refused by the server >&2; exit 3", "line");
    corral(&home, &["eval", "cat(2)"]);
    wait_for("the failure to be noted", || read(&state).contains(r#""failed":"#));
    let doctor = String::from_utf8_lossy(&corral(&home, &["doctor"]).stdout).to_string();
    let row = doctor.lines().find(|l| l.contains("audit log")).unwrap_or_else(|| panic!("no audit log row in:\n{doctor}"));
    assert!(row.starts_with('✗') && row.contains("ended with status 3: refused by the server"), "{row}");

    // Status 0 from a command that closed its input before the whole line: a line longer
    // than the pipe holds (64 KB) can't have reached it.
    settings(&home, "exec 0<&-; sleep 0.2; exit 0", "line");
    std::fs::remove_file(&state).unwrap();
    corral(&home, &["eval", &format!("x <- '{}'", "a".repeat(80_000))]);
    wait_for("the partial copy to be noted", || read(&state).contains(r#""failed":"#));
    assert!(read(&state).contains(r#""why":"input""#), "{}", read(&state));

    // A copy to a command since replaced, ending after the new one failed, leaves the
    // new one's failure as it was.
    settings(&home, "cat >/dev/null; sleep 2", "line");
    corral(&home, &["eval", "cat(3)"]);
    settings(&home, "cat >/dev/null; exit 4", "line");
    std::fs::remove_file(&state).unwrap();
    corral(&home, &["eval", "cat(4)"]);
    wait_for("the new command's failure", || read(&state).contains(r#""status":4"#));
    std::thread::sleep(Duration::from_millis(2500));
    let noted = read(&state);
    assert!(noted.contains("exit 4") && noted.contains(r#""last":"failed""#) && !noted.contains(r#""ok":"#), "{noted}");
    let _ = std::fs::remove_dir_all(&home);
}
