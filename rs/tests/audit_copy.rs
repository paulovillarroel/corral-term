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

/// Each line names its project, so that a log of many weeks can be read one project at a
/// time: with no console, the folder the command ran in, under your home folder as ~/…
/// (a copy of the line doesn't carry your user name), and anywhere else its real path.
#[test]
fn each_line_names_its_project() {
    let home = empty_home("audit-project");
    let log = home.join(".local/state/corral/audit.jsonl");
    settings(&home, "off", "line");
    let run_in = |dir: &Path| {
        Command::new(env!("CARGO_BIN_EXE_corral"))
            .args(["eval", "1 + 1"]).current_dir(dir)
            .env_clear().env("HOME", &home).env("PATH", "/usr/bin:/bin").env("CORRAL_LANG", "en")
            .output().unwrap()
    };
    let survey = home.join("work/survey");
    std::fs::create_dir_all(&survey).unwrap();
    run_in(&survey);
    assert!(read(&log).lines().last().unwrap_or("").contains(r#""project":"~/work/survey""#), "{}", read(&log));

    let elsewhere = std::env::temp_dir().join(format!("corral-test-audit-elsewhere-{}", std::process::id()));
    std::fs::create_dir_all(&elsewhere).unwrap();
    run_in(&elsewhere);
    let real = std::fs::canonicalize(&elsewhere).unwrap();
    assert!(read(&log).lines().last().unwrap_or("").contains(&format!(r#""project":"{}""#, real.display())), "{}", read(&log));
    let _ = std::fs::remove_dir_all(&elsewhere);
    let _ = std::fs::remove_dir_all(&home);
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

/// A collector of OpenTelemetry's, as far as these tests need one: it answers each request
/// with `status` and `answer`, and hands over each request's headers and body.
fn collector(status: &'static str, answer: &'static str) -> (String, std::sync::mpsc::Receiver<(String, String)>) {
    let (url, got, _) = switched_collector(status, answer, true);
    (url, got)
}

/// A collector that answers `status` while it is up, and 503 while it isn't: the switch it
/// returns says which.
fn switched_collector(status: &'static str, answer: &'static str, up: bool)
                      -> (String, std::sync::mpsc::Receiver<(String, String)>, std::sync::Arc<std::sync::atomic::AtomicBool>) {
    use std::io::{BufRead, BufReader, Read, Write};
    let switch = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(up));
    let is_up = switch.clone();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut head = String::new();
            let mut length = 0usize;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = n.trim().parse().unwrap_or(0);
                }
                head.push_str(&line);
            }
            let mut body = vec![0; length];
            let _ = reader.read_exact(&mut body);
            let mut stream = stream;
            let (status, answer) = if is_up.load(std::sync::atomic::Ordering::SeqCst) { (status, answer) } else { ("503 Service Unavailable", "") };
            let _ = write!(stream, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}", answer.len());
            let _ = tx.send((head, String::from_utf8_lossy(&body).into_owned()));
        }
    });
    (url, rx, switch)
}

fn corral_with(home: &Path, args: &[&str], var: (&str, &str)) -> Output {
    Command::new(env!("CARGO_BIN_EXE_corral"))
        .args(args)
        .env_clear()
        .env("HOME", home)
        .env("PATH", "/usr/bin:/bin")
        .env("CORRAL_LANG", "en")
        .env(var.0, var.1)
        .output()
        .unwrap()
}

/// With `audit_forward otlp URL`, each new line goes to the collector as an OpenTelemetry
/// log record (OTLP over HTTP, as JSON): the line whole as its body, its fields as
/// attributes, and the trace of the agent's tool call when TRACEPARENT names one.
#[test]
fn each_new_line_goes_to_an_opentelemetry_collector() {
    let home = empty_home("audit-otlp");
    let log = home.join(".local/state/corral/audit.jsonl");
    let state = home.join(".local/state/corral/audit-forward.json");
    let (url, got) = collector("200 OK", r#"{"partialSuccess":{}}"#);
    settings(&home, &format!("otlp {url}"), "line");
    // Your ~/.curlrc doesn't change where a copy goes: curl would send it to a proxy that
    // isn't there, or follow a redirect, if it read this.
    std::fs::write(home.join(".curlrc"), "proxy = \"http://127.0.0.1:9\"\nlocation\n").unwrap();
    let traceparent = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";
    corral_with(&home, &["eval", "--lang", "r", "cat('to the collector')"], ("TRACEPARENT", traceparent));
    let (head, body) = got.recv_timeout(Duration::from_secs(20)).expect("the collector got nothing");
    assert!(head.starts_with("POST /v1/logs HTTP/1.1"), "{head}");
    assert!(head.to_ascii_lowercase().contains("content-type: application/json"), "{head}");
    let line = read(&log).lines().last().unwrap().to_string();
    let quoted_line = quoted(&line);
    assert!(body.contains(&format!(r#""body":{{"stringValue":{quoted_line}}}"#)), "the body is the line as the log has it:\n{body}");
    assert!(body.contains(r#"{"key":"service.name","value":{"stringValue":"corral"}}"#), "{body}");
    assert!(body.contains(r#""eventName":"corral.audit""#), "{body}");
    assert!(body.contains(r#"{"key":"corral.lang","value":{"stringValue":"r"}}"#), "{body}");
    assert!(body.contains(r#""traceId":"4bf92f3577b34da6a3ce929d0e0e4736","spanId":"00f067aa0ba902b7","flags":1"#), "{body}");
    wait_for("the copy to be noted", || read(&state).contains(r#""ok":"#));
    let doctor = String::from_utf8_lossy(&corral(&home, &["doctor"]).stdout).to_string();
    let row = doctor.lines().find(|l| l.contains("audit log")).unwrap_or_else(|| panic!("no audit log row in:\n{doctor}"));
    assert!(row.starts_with('✓') && row.contains(&format!("OpenTelemetry at {url}/v1/logs")) && row.contains("got there"), "{row}");

    // A fingerprint: no code and no fields, the same line --digests lists.
    // A collector on this machine is reached directly, even with a proxy set: curl would
    // otherwise send a copy for 127.0.0.1 through it.
    settings(&home, &format!("otlp {url}/v1/logs"), "digest");
    corral_with(&home, &["eval", "cat('only its fingerprint')"], ("http_proxy", "http://127.0.0.1:9"));
    let (_, body) = got.recv_timeout(Duration::from_secs(20)).expect("the collector got nothing");
    assert!(!body.contains("only its fingerprint") && !body.contains("corral.lang") && !body.contains("traceId"), "{body}");
    let digests = String::from_utf8_lossy(&corral(&home, &["audit", "--digests"]).stdout).to_string();
    let last = quoted(digests.lines().last().unwrap());
    assert!(body.contains(&format!(r#""body":{{"stringValue":{last}}}"#)), "{body}\n{digests}");
    let _ = std::fs::remove_dir_all(&home);
}

/// A collector that refuses the record, by its HTTP status or in an answer of 200, or that
/// isn't there: the copy failed, and corral doctor says why.
#[test]
fn a_record_the_collector_refuses_is_a_failed_copy() {
    let home = empty_home("audit-otlp-fails");
    let state = home.join(".local/state/corral/audit-forward.json");
    let doctor_row = |home: &Path| {
        let doctor = String::from_utf8_lossy(&corral(home, &["doctor"]).stdout).to_string();
        doctor.lines().find(|l| l.contains("audit log")).unwrap_or_else(|| panic!("no audit log row in:\n{doctor}")).to_string()
    };

    let (url, got) = collector("200 OK", r#"{"partialSuccess":{"rejectedLogRecords":"1","errorMessage":"record too large"}}"#);
    settings(&home, &format!("otlp {url}"), "line");
    corral(&home, &["eval", "cat(1)"]);
    got.recv_timeout(Duration::from_secs(20)).expect("the collector got nothing");
    wait_for("the rejection to be noted", || read(&state).contains(r#""failed":"#));
    let row = doctor_row(&home);
    assert!(row.starts_with('✗') && row.contains("the collector rejected it: record too large"), "{row}");

    let (url, got) = collector("401 Unauthorized", "{}");
    settings(&home, &format!("otlp {url}"), "line");
    corral(&home, &["eval", "cat(2)"]);
    got.recv_timeout(Duration::from_secs(20)).expect("the collector got nothing");
    wait_for("the refusal to be noted", || read(&state).contains(r#""status":22"#));
    assert!(doctor_row(&home).contains("401"), "{}", doctor_row(&home));

    // A redirect, which curl doesn't follow: the record didn't get there.
    let (url, got) = collector("302 Found", "");
    settings(&home, &format!("otlp {url}"), "line");
    corral(&home, &["eval", "cat(2.5)"]);
    got.recv_timeout(Duration::from_secs(20)).expect("the collector got nothing");
    wait_for("the redirect to be noted", || read(&state).contains("HTTP 302"));
    assert!(doctor_row(&home).contains("HTTP 302"), "{}", doctor_row(&home));

    // Nobody listening on the port.
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    settings(&home, &format!("otlp http://127.0.0.1:{closed}"), "line");
    corral(&home, &["eval", "cat(3)"]);
    wait_for("the missing collector to be noted", || read(&state).contains(r#""status":7"#));
    let _ = std::fs::remove_dir_all(&home);
}

/// With the sensitive profile Corral keeps to the machine: a collector elsewhere gets
/// nothing, and corral doctor says why; one on this machine still gets each line.
#[test]
fn the_sensitive_profile_sends_only_to_a_collector_here() {
    let home = empty_home("audit-otlp-sensitive");
    let state = home.join(".local/state/corral/audit-forward.json");
    let profile = Command::new(env!("CARGO_BIN_EXE_corral")).args(["profile", "sensitive"]).env_clear()
        .env("HOME", &home).env("PATH", "/usr/bin:/bin").env("CORRAL_LANG", "en")
        .env("HERDR_PLUGIN_ID", "corral").output().unwrap();
    assert!(profile.status.success(), "{}", String::from_utf8_lossy(&profile.stderr));
    let with = |forward: &str| {
        let path = home.join(".config/corral/config.json");
        let mut cfg = read(&path);
        cfg = cfg.trim_end().trim_end_matches('}').to_string();
        std::fs::write(&path, format!(r#"{cfg},"audit_forward":{}}}"#, quoted(forward))).unwrap();
    };
    // TEST-NET-1: never reached, and nothing may try.
    with("otlp http://192.0.2.1:4318");
    let start = Instant::now();
    corral(&home, &["eval", "cat('kept here')"]);
    wait_for("the copy kept here to be noted", || read(&state).contains(r#""why":"local-only""#));
    assert!(start.elapsed() < Duration::from_secs(5), "it tried the address: {:?}", start.elapsed());
    let doctor = String::from_utf8_lossy(&corral(&home, &["doctor"]).stdout).to_string();
    let row = doctor.lines().find(|l| l.contains("audit log")).unwrap_or_else(|| panic!("no audit log row in:\n{doctor}"));
    assert!(row.starts_with('✗') && row.contains("sensitive profile keeps Corral to this machine"), "{row}");

    let (url, got) = collector("200 OK", "{}");
    let original = read(&home.join(".config/corral/config.json")).replace(r#","audit_forward":"otlp http://192.0.2.1:4318"}"#, "}");
    std::fs::write(home.join(".config/corral/config.json"), original).unwrap();
    with(&format!("otlp {url}"));
    corral(&home, &["eval", "cat('to a collector here')"]);
    let (_, body) = got.recv_timeout(Duration::from_secs(20)).expect("the collector here got nothing");
    assert!(body.contains("to a collector here"), "{body}");
    let _ = std::fs::remove_dir_all(&home);
}

/// `corral config audit_forward otlp URL`, the URL not in quotes with the word before it:
/// both words are the setting, not just the first.
#[test]
fn an_otlp_address_typed_without_quotes_is_kept() {
    let home = empty_home("audit-otlp-words");
    let out = Command::new(env!("CARGO_BIN_EXE_corral")).args(["config", "audit_forward", "otlp", "http://127.0.0.1:9"]).env_clear()
        .env("HOME", &home).env("PATH", "/usr/bin:/bin").env("CORRAL_LANG", "en")
        .env("HERDR_PLUGIN_ID", "corral").output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let cfg = read(&home.join(".config/corral/config.json"));
    assert!(cfg.contains(r#""audit_forward": "otlp http://127.0.0.1:9""#), "{cfg}");
    let _ = std::fs::remove_dir_all(&home);
}

fn doctor_row(home: &Path) -> String {
    let doctor = String::from_utf8_lossy(&corral(home, &["doctor"]).stdout).to_string();
    doctor.lines().find(|l| l.contains("audit log")).unwrap_or_else(|| panic!("no audit log row in:\n{doctor}")).to_string()
}

/// The copies waiting in audit-pending/, as their notes say: those in place, not one still
/// being written under another name.
fn waiting(home: &Path) -> Vec<String> {
    let mut notes: Vec<String> = std::fs::read_dir(home.join(".local/state/corral/audit-pending")).into_iter().flatten().flatten()
        .map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "json")).map(|p| read(&p)).collect();
    notes.sort();
    notes
}

fn copied_codes(copy: &Path) -> Vec<String> {
    let mut codes: Vec<String> = read(copy).lines().filter_map(|l| Some(l.split(r#""code":""#).nth(1)?.split('"').next()?.to_string())).collect();
    codes.sort();
    codes
}

/// Copies that didn't get there wait, each noted by its line's SHA-256 and time, and doctor
/// counts them; once a later copy gets there, the same background process sends them again,
/// oldest first, made as they were. A copy whose process ended without a word (the machine
/// shut down while it was sent) waits too.
#[test]
fn copies_that_didnt_get_there_go_again_when_one_does() {
    let home = empty_home("audit-copy-resend");
    let (up, copy) = (home.join("up"), home.join("copy.jsonl"));
    let cmd = format!("test -e '{}' && cat >> '{}'", up.display(), copy.display());
    settings(&home, &cmd, "line");
    corral(&home, &["eval", "cat(1)"]);
    corral(&home, &["eval", "cat(2)"]);
    wait_for("two failed copies", || waiting(&home).iter().filter(|n| n.contains(r#""state":"failed""#)).count() == 2);
    let notes = waiting(&home);
    assert!(notes.iter().all(|n| n.contains(r#""sha256":""#) && n.contains(r#""tries":1"#) && !n.contains("cat(")), "a note names its line, without its content: {notes:#?}");
    // A note on a line older than the log keeps doesn't count, and is let go.
    let dir = home.join(".local/state/corral/audit-pending");
    let old = dir.join("1000000000000000000-0000000000000000.json");
    std::fs::write(&old, format!(r#"{{"sha256":"00","time":"2001-09-09 01:46:40","nanos":"1000000000000000000","command":{},"digest":false,"state":"failed","since":1000000000,"tries":1}}"#, quoted(&cmd))).unwrap();
    let row = doctor_row(&home);
    assert!(row.starts_with('✗') && row.contains("2 lines didn't get there: corral audit --resend"), "{row}");

    // One of them as if its process had ended mid-send, more than its minute ago.
    let first = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.path()).filter(|p| *p != old).min().unwrap();
    let ago = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() - 200;
    let note = read(&first).replace(r#""state":"failed""#, r#""state":"sending""#);
    let note = note.split(r#""since":"#).next().unwrap().to_string() + &format!(r#""since":{ago},"tries":0}}"#);
    std::fs::write(&first, note).unwrap();

    std::fs::write(&up, "").unwrap();
    corral(&home, &["eval", "cat(3)"]);
    wait_for("the waiting copies to be sent", || copied_codes(&copy).len() == 3);
    assert_eq!(copied_codes(&copy), ["cat(1)", "cat(2)", "cat(3)"], "each once");
    wait_for("their notes to go", || waiting(&home).is_empty());
    let row = doctor_row(&home);
    assert!(row.starts_with('✓') && !row.contains("didn't get there"), "{row}");
    let _ = std::fs::remove_dir_all(&home);
}

/// `corral audit --resend` sends the waiting copies now: it says how many got there, and
/// fails with why the first that didn't, which waits again. A line no longer in the log
/// isn't sent, and notes for a destination you since changed are let go.
#[test]
fn corral_audit_resend_sends_the_waiting_copies_now() {
    let home = empty_home("audit-copy-resend-now");
    let (up, copy) = (home.join("up"), home.join("copy.jsonl"));
    let cmd = format!("test -e '{}' && cat >> '{}'", up.display(), copy.display());
    settings(&home, "off", "line");
    let out = corral(&home, &["audit", "--resend"]);
    assert!(!out.status.success() && String::from_utf8_lossy(&out.stderr).contains("no copy of the audit log is set"), "{out:?}");

    settings(&home, &cmd, "line");
    let out = corral(&home, &["audit", "--resend"]);
    assert!(out.status.success() && String::from_utf8_lossy(&out.stdout).contains("No line waits to be copied to"), "{out:?}");
    for i in 1..=3 {
        corral(&home, &["eval", &format!("cat({i})")]);
    }
    wait_for("three failed copies", || waiting(&home).iter().filter(|n| n.contains(r#""state":"failed""#)).count() == 3);

    // Still down: none gets there, and they wait again.
    let out = corral(&home, &["audit", "--resend"]);
    let said = String::from_utf8_lossy(&out.stderr).to_string();
    assert!(!out.status.success() && said.contains("0 of 3 lines got to") && said.contains("3 still wait, the first because it ended with status 1"), "{said}");
    assert_eq!(waiting(&home).len(), 3);

    // The first line gone from the log; the destination back.
    let log = home.join(".local/state/corral/audit.jsonl");
    let kept: Vec<String> = read(&log).lines().filter(|l| !l.contains("cat(1)")).map(String::from).collect();
    std::fs::write(&log, kept.join("\n") + "\n").unwrap();
    std::fs::write(&up, "").unwrap();
    let out = corral(&home, &["audit", "--resend"]);
    let said = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(out.status.success() && said.contains("2 of 2 lines got to") && said.contains("(not sent: 1 no longer in the log)"), "{said}");
    assert_eq!(copied_codes(&copy), ["cat(2)", "cat(3)"]);
    assert!(waiting(&home).is_empty());

    // A copy waiting for a destination you then changed is let go.
    std::fs::remove_file(&up).unwrap();
    corral(&home, &["eval", "cat(4)"]);
    // Failed, not just noted: a copy still being sent notes its failure after the resend
    // below let its note go.
    wait_for("a failed copy", || waiting(&home).iter().any(|n| n.contains(r#""state":"failed""#)));
    settings(&home, "cat >/dev/null", "line");
    assert!(!doctor_row(&home).contains("didn't get there"), "{}", doctor_row(&home));
    let out = corral(&home, &["audit", "--resend"]);
    assert!(String::from_utf8_lossy(&out.stdout).contains("No line waits"), "{out:?}");
    assert!(waiting(&home).is_empty());
    let _ = std::fs::remove_dir_all(&home);
}

/// A record the collector didn't take goes again, once it takes one, exactly as it was
/// first made: its time, its trace, and the line's SHA-256 (corral.sha256, as `corral audit
/// --digests` lists it), so a backend can tell a copy sent again from another line.
#[test]
fn a_record_sent_again_is_the_record_first_made() {
    let home = empty_home("audit-otlp-resend");
    let (url, got, up) = switched_collector("200 OK", r#"{"partialSuccess":{}}"#, false);
    settings(&home, &format!("otlp {url}"), "line");
    let traceparent = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";
    corral_with(&home, &["eval", "cat('first')"], ("TRACEPARENT", traceparent));
    let (_, first) = got.recv_timeout(Duration::from_secs(20)).expect("the collector got nothing");
    wait_for("the failed copy's note", || waiting(&home).iter().any(|n| n.contains(r#""state":"failed""#)));
    up.store(true, std::sync::atomic::Ordering::SeqCst);
    corral(&home, &["eval", "cat('second')"]);
    let (_, second) = got.recv_timeout(Duration::from_secs(20)).expect("the collector got nothing");
    assert!(second.contains("second"), "{second}");
    let (_, again) = got.recv_timeout(Duration::from_secs(20)).expect("the first record wasn't sent again");
    assert_eq!(again, first, "the record sent again is the one first made");
    let digests = String::from_utf8_lossy(&corral(&home, &["audit", "--digests"]).stdout).to_string();
    let sha = digests.lines().next().and_then(|l| l.split(r#""sha256":""#).nth(1)).and_then(|r| r.split('"').next()).unwrap().to_string();
    assert!(again.contains(&format!(r#"{{"key":"corral.sha256","value":{{"stringValue":"{sha}"}}}}"#)), "{again}");
    wait_for("its note to go", || waiting(&home).is_empty());
    let _ = std::fs::remove_dir_all(&home);
}

/// A log that can't be read, or a resend lock that can't be taken, leaves the waiting
/// copies as they are: they go once it can.
#[test]
fn copies_wait_while_the_log_cant_be_read() {
    let home = empty_home("audit-copy-unread-log");
    let (up, copy) = (home.join("up"), home.join("copy.jsonl"));
    settings(&home, &format!("test -e '{}' && cat >> '{}'", up.display(), copy.display()), "line");
    corral(&home, &["eval", "cat(1)"]);
    corral(&home, &["eval", "cat(2)"]);
    wait_for("two failed copies", || waiting(&home).iter().filter(|n| n.contains(r#""state":"failed""#)).count() == 2);
    // A folder where the log goes, the log itself kept aside.
    let log = home.join(".local/state/corral/audit.jsonl");
    let aside = home.join("audit.jsonl");
    std::fs::rename(&log, &aside).unwrap();
    std::fs::create_dir(&log).unwrap();
    std::fs::write(&up, "").unwrap();
    let out = corral(&home, &["audit", "--resend"]);
    let said = String::from_utf8_lossy(&out.stderr).to_string();
    assert!(!out.status.success() && said.contains("the audit log can't be read, so nothing was sent and 2 lines still wait"), "{said}");
    assert_eq!(waiting(&home).len(), 2, "the notes are kept");
    std::fs::remove_dir(&log).unwrap();
    std::fs::rename(&aside, &log).unwrap();
    // Nor is anything sent without the lock that keeps two resends apart.
    let lock = home.join(".local/state/corral/audit-resend.lock");
    let _ = std::fs::remove_file(&lock);
    std::fs::create_dir(&lock).unwrap();
    let out = corral(&home, &["audit", "--resend"]);
    let said = String::from_utf8_lossy(&out.stderr).to_string();
    assert!(!out.status.success() && said.contains("nothing was sent: the lock that keeps two resends apart (audit-resend.lock) can't be taken"), "{said}");
    assert_eq!(waiting(&home).len(), 2, "the notes are kept");
    std::fs::remove_dir(&lock).unwrap();
    let out = corral(&home, &["audit", "--resend"]);
    assert!(out.status.success() && String::from_utf8_lossy(&out.stdout).contains("2 of 2 lines got to"), "{out:?}");
    assert_eq!(copied_codes(&copy), ["cat(1)", "cat(2)"]);
    let _ = std::fs::remove_dir_all(&home);
}

/// Settings changed while copies are sent again apply to the next one: a copy for whole
/// lines isn't sent once you choose fingerprints.
#[test]
fn a_change_meanwhile_applies_to_the_next_copy_sent_again() {
    let home = empty_home("audit-copy-resend-change");
    let (up, copy) = (home.join("up"), home.join("copy.jsonl"));
    let cmd = format!("test -e '{}' && sleep 2 && cat >> '{}'", up.display(), copy.display());
    settings(&home, &cmd, "line");
    for i in 1..=3 {
        corral(&home, &["eval", &format!("cat({i})")]);
    }
    wait_for("three failed copies", || waiting(&home).iter().filter(|n| n.contains(r#""state":"failed""#)).count() == 3);
    std::fs::write(&up, "").unwrap();
    let resend = Command::new(env!("CARGO_BIN_EXE_corral"))
        .args(["audit", "--resend"]).env_clear().env("HOME", &home).env("PATH", "/usr/bin:/bin").env("CORRAL_LANG", "en")
        .stdout(std::process::Stdio::piped()).spawn().unwrap();
    // While the first copy is being sent (two seconds), you choose fingerprints.
    wait_for("the first copy to be sending", || waiting(&home).iter().any(|n| n.contains(r#""state":"sending""#)));
    settings(&home, &cmd, "digest");
    let out = resend.wait_with_output().unwrap();
    let said = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(out.status.success() && said.contains("1 of 1 lines got to") && said.contains("(not sent: 2 let go, since your settings changed meanwhile)"), "{said}");
    assert_eq!(copied_codes(&copy), ["cat(1)"], "only the copy sent before the change");
    assert!(waiting(&home).is_empty(), "the others are let go: {:#?}", waiting(&home));
    let _ = std::fs::remove_dir_all(&home);
}
