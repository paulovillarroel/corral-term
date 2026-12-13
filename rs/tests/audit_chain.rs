//! The audit log's links: each line names the SHA-256 of the one before it, the cut of old
//! lines notes the last one it removed, and Corral notes the last line it wrote, so that
//! `corral audit --verify` shows a line changed, removed or added after it was written.
//! With an empty home and no herdr, `corral eval` can't run its code and still writes its
//! line in the log, which is all these tests need.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn empty_home(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("corral-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join(".config/corral")).unwrap();
    std::fs::create_dir_all(dir.join(".local/state/corral")).unwrap();
    settings(&dir, "");
    dir
}

/// Corral's settings, written as a file, with `more` fields added.
fn settings(home: &Path, more: &str) {
    std::fs::write(home.join(".config/corral/config.json"), format!(r#"{{"update_check":"off","telemetry":"off"{more}}}"#)).unwrap();
}

fn corral(home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_corral"))
        .args(args)
        .current_dir(home)
        .env_clear()
        .env("HOME", home)
        .env("PATH", "/usr/bin:/bin")
        .env("CORRAL_LANG", "en")
        .output()
        .unwrap()
}

fn text(out: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
}

fn state(home: &Path, name: &str) -> PathBuf {
    home.join(".local/state/corral").join(name)
}

fn lines(home: &Path) -> Vec<String> {
    std::fs::read_to_string(state(home, "audit.jsonl")).unwrap().lines().map(String::from).collect()
}

fn write_log(home: &Path, lines: &[String]) {
    std::fs::write(state(home, "audit.jsonl"), lines.iter().map(|l| format!("{l}\n")).collect::<String>()).unwrap();
}

/// Bytes' SHA-256, by sha256sum, or shasum on a Mac without it; each call in a file of its
/// own, since the tests run at once.
fn sha(bytes: &str) -> String {
    static CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!("corral-test-sha-{}-{n}", std::process::id()));
    std::fs::write(&path, bytes).unwrap();
    let out = Command::new("sha256sum").arg(&path).output()
        .or_else(|_| Command::new("shasum").args(["-a", "256"]).arg(&path).output()).unwrap();
    let _ = std::fs::remove_file(&path);
    String::from_utf8_lossy(&out.stdout).split_whitespace().next().unwrap().to_string()
}

fn prev(line: &str) -> String {
    let at = line.find(r#""prev":""#).expect(line) + 8;
    line[at..at + 64].to_string()
}

fn doctor_row(home: &Path) -> String {
    text(&corral(home, &["doctor"])).lines().find(|l| l.contains("audit log links")).unwrap_or("").to_string()
}

#[test]
fn each_line_names_the_one_before_it_and_verify_follows_them() {
    let home = empty_home("audit-links");
    for code in ["x <- 1", "x <- 2", "x <- 3"] {
        corral(&home, &["eval", code]);
    }
    let log = lines(&home);
    assert_eq!(log.len(), 3, "{log:?}");
    assert_eq!(prev(&log[0]), sha(""), "the first line of a log no cut came before names nothing");
    assert_eq!((prev(&log[1]), prev(&log[2])), (sha(&log[0]), sha(&log[1])));
    let last = std::fs::read_to_string(state(&home, "audit-last.json")).unwrap();
    assert!(last.contains(&sha(&log[2])), "{last}");

    let out = corral(&home, &["audit", "--verify"]);
    assert!(out.status.success() && text(&out).contains("✓ The audit log's 3 lines written since"), "{}", text(&out));
    assert!(text(&out).contains("only a copy elsewhere shows"), "{}", text(&out));
    assert!(doctor_row(&home).contains("3 lines, each following the one it was written after"), "{}", doctor_row(&home));

    // A fingerprint lists the line before it too, so a copy's lines link as the log's do.
    let digests = text(&corral(&home, &["audit", "--digests"]));
    let fingerprints: Vec<&str> = digests.lines().collect();
    assert!(fingerprints[2].contains(&format!(r#""sha256":"{}","prev":"{}""#, sha(&log[2]), sha(&log[1]))), "{digests}");

    // A line changed by hand: the next one says so, --verify fails, and doctor says where.
    let mut changed = log.clone();
    changed[1] = changed[1].replace("x <- 2", "x <- 9");
    write_log(&home, &changed);
    let out = corral(&home, &["audit", "--verify"]);
    assert!(!out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("line 3 (") && text(&out).contains("line 2 was changed"), "{}", text(&out));
    assert!(doctor_row(&home).contains("✗") && doctor_row(&home).contains("1 break(s); the first, line 3"), "{}", doctor_row(&home));
    // The last line removed: nothing points at it, and the note of the last one written shows it.
    write_log(&home, &log[..2]);
    assert!(text(&corral(&home, &["audit", "--verify"])).contains("the last line Corral wrote"));
    // A line written after that names the one removed, so it stays shown.
    corral(&home, &["eval", "x <- 4"]);
    let after = lines(&home);
    assert_eq!(prev(&after[2]), sha(&log[2]));
    let out = text(&corral(&home, &["audit", "--verify"]));
    assert!(out.contains("1 place") && out.contains("line 3 (") && out.contains("another line than line 2"), "{out}");
    // No note of the last line written: the end can't be checked, and --verify says so.
    std::fs::remove_file(state(&home, "audit-last.json")).unwrap();
    assert!(text(&corral(&home, &["audit", "--verify"])).contains("Corral has no note of the last line it wrote"));
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn the_cut_of_old_lines_notes_where_the_first_line_left_points() {
    let home = empty_home("audit-links-cut");
    // Two old lines, linked, and one of today's after them.
    let a = format!(r#"{{"decision":"ran","code":"a","time":"2020-01-01 10:00:00","prev":"{}"}}"#, sha(""));
    let b = format!(r#"{{"decision":"ran","code":"b","time":"2020-01-02 10:00:00","prev":"{}"}}"#, sha(&a));
    let c = format!(r#"{{"decision":"ran","code":"c","time":"2099-01-01 10:00:00","prev":"{}"}}"#, sha(&b));
    write_log(&home, &[a, b.clone(), c.clone()]);
    std::fs::write(state(&home, "audit-last.json"), format!(r#"{{"sha256":"{}","time":"t"}}"#, sha(&c))).unwrap();
    settings(&home, r#","audit_days":"30""#);
    corral(&home, &["eval", "x <- 1"]);
    let log = lines(&home);
    assert_eq!(log.len(), 2, "the two old lines go: {log:?}");
    assert_eq!(prev(&log[1]), sha(&c));
    let cut = std::fs::read_to_string(state(&home, "audit-cut.json")).unwrap();
    assert!(cut.contains(&sha(&b)) && cut.contains(r#""lines":2"#), "{cut}");
    let out = corral(&home, &["audit", "--verify"]);
    assert!(out.status.success() && text(&out).contains("follows the last of the 2 lines the cut of old lines (audit_days) removed"), "{}", text(&out));

    // A line removed from the start some other way.
    write_log(&home, &log[1..]);
    let out = corral(&home, &["audit", "--verify"]);
    assert!(!out.status.success() && text(&out).contains("isn't the last one the cut of old lines (audit_days) removed"), "{}", text(&out));
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn a_line_cut_short_stays_one_and_the_next_starts_its_own() {
    let home = empty_home("audit-links-short");
    corral(&home, &["eval", "x <- 1"]);
    // A write cut short, by a full disk say: no newline at its end.
    let mut f = std::fs::OpenOptions::new().append(true).open(state(&home, "audit.jsonl")).unwrap();
    std::io::Write::write_all(&mut f, br#"{"decision":"ran","ti"#).unwrap();
    drop(f);
    corral(&home, &["eval", "x <- 2"]);
    let log = lines(&home);
    assert_eq!(log.len(), 3, "{log:?}");
    assert_eq!(log[1], r#"{"decision":"ran","ti"#);
    assert_eq!(prev(&log[2]), sha(&log[0]), "the next line names the last one Corral wrote");
    let out = corral(&home, &["audit", "--verify"]);
    assert!(text(&out).contains("line 2: it isn't a whole line Corral wrote") && text(&out).contains("1 place"), "{}", text(&out));
    let _ = std::fs::remove_dir_all(&home);
}

/// Lines written at once link one after another, with audit.lock and, when it can't be
/// opened, with the log itself locked in its place.
#[test]
fn lines_written_at_once_link_one_after_another() {
    for (name, without_lock) in [("audit-links-at-once", false), ("audit-links-nolock", true)] {
        let home = empty_home(name);
        if without_lock {
            // audit.lock can't be opened: a folder in its place.
            std::fs::create_dir_all(state(&home, "audit.lock")).unwrap();
        }
        let writers: Vec<_> = (0..12).map(|i| {
            let home = home.clone();
            std::thread::spawn(move || { corral(&home, &["eval", &format!("x <- {i}")]); })
        }).collect();
        for w in writers {
            w.join().unwrap();
        }
        assert_eq!(lines(&home).len(), 12);
        let out = corral(&home, &["audit", "--verify"]);
        assert!(out.status.success(), "without audit.lock: {without_lock}\n{}", text(&out));
        let _ = std::fs::remove_dir_all(&home);
    }
}
