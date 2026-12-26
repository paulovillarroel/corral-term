//! Mirador's local API answers only with its token and only to its own address.
//! A request without the token, or one carrying another Host (a page on another
//! site that rebinds its DNS name to 127.0.0.1), gets 403.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

mod common;
use common::field;

struct Mirador {
    child: Child,
    home: PathBuf,
    port: u16,
    token: String,
}

impl Drop for Mirador {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

/// A Mirador of its own for each test: tests run at the same time.
fn start(name: &str) -> Mirador {
    let home = std::env::temp_dir().join(format!("corral-test-mirador-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_corral"))
        .arg("_mirador")
        .env_clear()
        .env("HOME", &home)
        .env("PATH", "/usr/bin:/bin")
        .env("CORRAL_LANG", "en")
        .env("CORRAL_MIRADOR_PORT", "0") // any free port
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let info = home.join(".local/state/corral/mirador.json");
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some((port, token)) = std::fs::read_to_string(&info).ok()
            .and_then(|t| Some((field(&t, "port")?.parse().ok()?, field(&t, "token")?)))
        {
            return Mirador { child, home, port, token };
        }
        assert!(Instant::now() < end, "Mirador didn't write {}", info.display());
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Send a raw request; the status code and the body that came back. A POST sends `{}`.
fn request(port: u16, method: &str, host: &str, path: &str, token: Option<&str>) -> (u16, String) {
    request_with(port, method, host, path, token, (method == "POST").then_some("{}"))
}

/// The same, with a JSON body of its own.
fn request_with(port: u16, method: &str, host: &str, path: &str, token: Option<&str>, body: Option<&str>) -> (u16, String) {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n");
    if let Some(t) = token {
        req += &format!("X-Corral-Token: {t}\r\n");
    }
    match body {
        Some(b) => req += &format!("Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{b}", b.len()),
        None => req += "\r\n",
    }
    s.write_all(req.as_bytes()).unwrap();
    let mut reply = String::new();
    let _ = s.read_to_string(&mut reply);
    let code = reply.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    let body = reply.split_once("\r\n\r\n").map(|(_, b)| b.to_string()).unwrap_or_default();
    (code, body)
}

#[test]
fn the_api_needs_the_token_and_its_own_address() {
    let m = start("token");
    let (port, token) = (m.port, m.token.as_str());
    let here = format!("127.0.0.1:{port}");

    assert_eq!(request(port, "GET", &here, "/api/ping", Some(token)).0, 200);
    assert_eq!(request(port, "GET", &format!("localhost:{port}"), "/api/ping", Some(token)).0, 200);
    assert_eq!(request(port, "GET", &here, &format!("/api/ping?token={token}"), None).0, 200, "the token in the URL works too");

    // Without the token, or with a wrong one of the same length.
    assert_eq!(request(port, "GET", &here, "/api/ping", None).0, 403);
    assert_eq!(request(port, "GET", &here, "/", None).0, 403, "not even the page");
    let mut wrong: Vec<char> = token.chars().collect();
    wrong[0] = if wrong[0] == 'a' { 'b' } else { 'a' };
    let wrong: String = wrong.into_iter().collect();
    assert_eq!(request(port, "GET", &here, "/api/ping", Some(&wrong)).0, 403);
    assert_eq!(request(port, "GET", &here, "/api/ping", Some(&token[..token.len() - 1])).0, 403);
    assert_eq!(request(port, "POST", &here, "/api/plots/clear", None).0, 403);

    // The right token from another address: DNS rebinding, or another port.
    assert_eq!(request(port, "GET", &format!("evil.example:{port}"), "/api/ping", Some(token)).0, 403);
    assert_eq!(request(port, "GET", "127.0.0.1", "/api/ping", Some(token)).0, 403);
    assert_eq!(request(port, "GET", &format!("127.0.0.1:{}", port.wrapping_add(1)), "/api/ping", Some(token)).0, 403);
}

/// A page that closes stops counting as open, so the next table (`m` in the variables
/// pane) opens a window. Its long wait for a change kept it counted for up to half a
/// minute after the window was gone; now the closed connection ends it, and a page that
/// says it is closing (its pagehide beacon) stops counting at once.
#[test]
fn a_page_that_closes_stops_counting_as_open() {
    let m = start("closed");
    let (port, token) = (m.port, m.token.as_str());
    let here = format!("127.0.0.1:{port}");
    let active = || request(port, "GET", &here, "/api/ping", Some(token)).1.contains("\"active\":true");
    // A page waiting for a change, as Mirador's page does: the state, then ?wait= on its rev.
    let page = || {
        let (_, state) = request(port, "GET", &here, "/api/state", Some(token));
        let rev = field(&state, "rev").expect("a rev");
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.write_all(format!("GET /api/state?wait={rev} HTTP/1.1\r\nHost: {here}\r\nX-Corral-Token: {token}\r\n\r\n").as_bytes()).unwrap();
        std::thread::sleep(Duration::from_millis(400));
        s
    };
    let gone_within = |limit: Duration| {
        let end = Instant::now() + limit;
        while active() {
            assert!(Instant::now() < end, "the page still counted as open after {limit:?}");
            std::thread::sleep(Duration::from_millis(200));
        }
    };

    // The window closes without a word: counted no longer than a page that stopped asking,
    // even right after Corral opened it (the grace while it loads ends once it asks).
    assert_eq!(request(port, "POST", &here, "/api/opened", Some(token)).0, 200);
    let waiting = page();
    assert!(active(), "a page waiting for a change counts as open");
    drop(waiting);
    gone_within(Duration::from_secs(10));

    // The page says it is closing: it stops counting at once, its wait included.
    let waiting = page();
    assert!(active());
    assert_eq!(request(port, "POST", &here, "/api/left", Some(token)).0, 200);
    assert!(!active(), "a page that said it was closing still counted");
    drop(waiting);
}

/// The DuckDB CLI Corral runs here: its own copy, else the one on the PATH.
fn duckdb_under_test() -> Option<PathBuf> {
    let data = std::env::var("XDG_DATA_HOME").map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".local/share"));
    let own = data.join("corral/tools/bin/duckdb");
    if own.is_file() {
        return Some(own);
    }
    std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join("duckdb")).find(|p| p.is_file())
}

/// A ~/.duckdbrc of yours doesn't reach Corral's DuckDB. The DuckDB CLI read it at start
/// and said so on stderr ("-- Loading resources from …"), which Corral reads with the
/// answers, so the first one wasn't JSON and every table failed, whatever the file held.
/// Needs a DuckDB CLI; without it, there is nothing to check.
#[test]
fn a_duckdbrc_of_yours_doesnt_reach_the_tables() {
    let Some(duckdb) = duckdb_under_test() else { return };
    let m = start("duckdbrc");
    let here = format!("127.0.0.1:{}", m.port);
    // Corral's copy where the installer puts it, and settings that change what DuckDB prints.
    let bin = m.home.join(".local/share/corral/tools/bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::os::unix::fs::symlink(&duckdb, bin.join("duckdb")).unwrap();
    std::fs::write(m.home.join(".duckdbrc"), ".timer on\n.mode box\n.headers off\n").unwrap();
    let csv = m.home.join("t.csv");
    std::fs::write(&csv, "id,name\n1,uno\n2,dos\n").unwrap();

    let body = format!(r#"{{"path":"{}"}}"#, csv.display());
    let (code, table) = request_with(m.port, "POST", &here, "/api/tables", Some(&m.token), Some(&body));
    assert_eq!(code, 200, "{table}");
    let id = field(&table, "id").expect("the table's id");
    let (code, rows) = request(m.port, "GET", &here, &format!("/api/table/rows?id={id}"), Some(&m.token));
    assert_eq!(code, 200, "{rows}");
    assert_eq!(field(&rows, "total").as_deref(), Some("2"), "{rows}");
    assert!(rows.contains(r#""name":"uno""#) && rows.contains(r#""name":"dos""#), "{rows}");
}

/// A table with Inf, -Inf and NaN, which the DuckDB CLI writes in -json as bare Infinity,
/// -Infinity and NaN: Mirador answered 400 ("JSON: invalid number"). Now its page gets
/// them as R writes them, `=` on one keeps its row, and the summary answers. Needs a
/// DuckDB CLI; without it, there is nothing to check.
#[test]
fn a_table_with_inf_and_nan() {
    let Some(duckdb) = duckdb_under_test() else { return };
    // DuckDB 1.4 writes NaN as null, which can't be told from NA: nothing of this to check.
    let nan = Command::new(&duckdb).args(["-init", "/dev/null", "-json", "-c", "SELECT 'nan'::DOUBLE AS x"])
        .env_remove("AI_AGENT").output().unwrap();
    if String::from_utf8_lossy(&nan.stdout).contains("null") {
        return;
    }
    let m = start("nonfinite");
    let here = format!("127.0.0.1:{}", m.port);
    let bin = m.home.join(".local/share/corral/tools/bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::os::unix::fs::symlink(&duckdb, bin.join("duckdb")).unwrap();
    // R's data.frame(dbl = c(1.5, NA, Inf, -Inf, NaN, 1e300)).
    let file = m.home.join("t.parquet");
    let made = Command::new(&duckdb).args(["-init", "/dev/null", "-c"])
        .arg(format!("COPY (SELECT dbl::DOUBLE AS dbl FROM (VALUES ('1.5'), (NULL), ('inf'), ('-inf'), ('nan'), ('1e300')) t(dbl)) TO '{}'", file.display()))
        .env_remove("AI_AGENT").output().unwrap();
    assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
    let body = format!(r#"{{"path":"{}"}}"#, file.display());
    let (code, table) = request_with(m.port, "POST", &here, "/api/tables", Some(&m.token), Some(&body));
    assert_eq!(code, 200, "{table}");
    let id = field(&table, "id").expect("the table's id");

    let (code, rows) = request(m.port, "GET", &here, &format!("/api/table/rows?id={id}"), Some(&m.token));
    assert_eq!(code, 200, "{rows}");
    // 1e300 goes with all its digits, which a browser reads as 1e300.
    let page = format!(r#""rows":[{{"dbl":1.5}},{{"dbl":null}},{{"dbl":"Inf"}},{{"dbl":"-Inf"}},{{"dbl":"NaN"}},{{"dbl":1{}}}]"#, "0".repeat(300));
    assert!(rows.contains(&page), "{rows}");
    // The page's `=` on a cell sends back what it got: {"eq": "dbl", "value": "Inf"}.
    for (value, label) in [("\"Inf\"", "dbl == Inf"), ("\"-Inf\"", "dbl == -Inf"), ("\"NaN\"", "is.nan(dbl)"), ("1.5", "dbl == 1.5")] {
        let filters: String = format!(r#"[{{"eq":"dbl","value":{value}}}]"#).bytes().map(|b| format!("%{b:02X}")).collect();
        let (code, rows) = request(m.port, "GET", &here, &format!("/api/table/rows?id={id}&filters={filters}"), Some(&m.token));
        assert_eq!(code, 200, "{rows}");
        assert_eq!(field(&rows, "total").as_deref(), Some("1"), "{value}: {rows}");
        assert!(rows.contains(&format!(r#""conditions":["{label}"]"#)), "{rows}");
    }
    let (code, summary) = request(m.port, "GET", &here, &format!("/api/table/summary?id={id}"), Some(&m.token));
    assert_eq!(code, 200, "{summary}");
    for want in [r#""min":"-Inf""#, r#""max":"NaN""#, r#""avg":"NaN""#, r#""std":"NaN""#, r#""count":6"#, r#""null_percentage":"16.67""#] {
        assert!(summary.contains(want), "{want}: {summary}");
    }
}

/// `=` on a list, a struct and a list with Inf, -Inf, NaN and NA: the cell the page got,
/// sent back as it is, keeps exactly its row. It kept none, DuckDB's text of the cell
/// compared with Corral's JSON of it. A map keeps its row when the browser sends back its
/// number-like keys in ascending order. Needs a DuckDB CLI; without it, nothing to check.
#[test]
fn equal_on_a_list_or_a_struct() {
    let Some(duckdb) = duckdb_under_test() else { return };
    // DuckDB 1.4 writes NaN as null, in a list too: nothing of the third column to check.
    let nan = Command::new(&duckdb).args(["-init", "/dev/null", "-json", "-c", "SELECT 'nan'::DOUBLE AS x"])
        .env_remove("AI_AGENT").output().unwrap();
    if String::from_utf8_lossy(&nan.stdout).contains("null") {
        return;
    }
    let m = start("nested");
    let here = format!("127.0.0.1:{}", m.port);
    let bin = m.home.join(".local/share/corral/tools/bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::os::unix::fs::symlink(&duckdb, bin.join("duckdb")).unwrap();
    let file = m.home.join("t.parquet");
    let made = Command::new(&duckdb).args(["-init", "/dev/null", "-c"])
        .arg(format!("COPY (SELECT i, l::DOUBLE[] AS l, s::STRUCT(a DOUBLE, b VARCHAR) AS s, li::DOUBLE[] AS li, m::MAP(INTEGER, VARCHAR) AS m FROM (VALUES \
                      (1, [1.5, 2], {{'a': 1.5, 'b': 'x'}}, ['1.5', 'inf', 'nan', '-inf'], MAP {{2: 'b', 1: 'a'}}), \
                      (2, [1.5, 3], {{'a': 2.5, 'b': 'x'}}, ['1.5', 'inf'], MAP {{1: 'a'}}), \
                      (3, [], {{'a': NULL, 'b': 'y'}}, ['nan', NULL], MAP {{}})) t(i, l, s, li, m)) TO '{}'", file.display()))
        .env_remove("AI_AGENT").output().unwrap();
    assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
    let body = format!(r#"{{"path":"{}"}}"#, file.display());
    let (code, table) = request_with(m.port, "POST", &here, "/api/tables", Some(&m.token), Some(&body));
    assert_eq!(code, 200, "{table}");
    let id = field(&table, "id").expect("the table's id");

    // Each cell as the page gets it, Inf, -Inf and NaN as R's text.
    let cells = [
        ("l", [r#"[1.5,2]"#, r#"[1.5,3]"#, r#"[]"#]),
        ("s", [r#"{"a":1.5,"b":"x"}"#, r#"{"a":2.5,"b":"x"}"#, r#"{"a":null,"b":"y"}"#]),
        ("li", [r#"[1.5,"Inf","NaN","-Inf"]"#, r#"[1.5,"Inf"]"#, r#"["NaN",null]"#]),
        ("m", [r#"{"2":"b","1":"a"}"#, r#"{"1":"a"}"#, r#"{}"#]),
    ];
    let (code, rows) = request(m.port, "GET", &here, &format!("/api/table/rows?id={id}"), Some(&m.token));
    assert_eq!(code, 200, "{rows}");
    for r in 0..3 {
        let row = format!(r#"{{"i":{},"l":{},"s":{},"li":{},"m":{}}}"#, r + 1, cells[0].1[r], cells[1].1[r], cells[2].1[r], cells[3].1[r]);
        assert!(rows.contains(&row), "{row}: {rows}");
    }
    // The page's `=` on a cell sends back what it got: {"eq": "li", "value": [1.5, "Inf"]};
    // the browser puts number-like keys first, in ascending order: {"1":"a","2":"b"}.
    let mut cells = cells;
    cells[3].1[0] = r#"{"1":"a","2":"b"}"#;
    for (name, values) in cells {
        for (r, value) in values.iter().enumerate() {
            let filters: String = format!(r#"[{{"eq":"{name}","value":{value}}}]"#).bytes().map(|b| format!("%{b:02X}")).collect();
            let (code, rows) = request(m.port, "GET", &here, &format!("/api/table/rows?id={id}&filters={filters}"), Some(&m.token));
            assert_eq!(code, 200, "{rows}");
            assert_eq!(field(&rows, "total").as_deref(), Some("1"), "{name} == {value}: {rows}");
            assert!(rows.contains(&format!(r#""rows":[{{"i":{},"#, r + 1)), "{name} == {value}: {rows}");
            let label = format!("{name} == {value}").replace('"', "\\\"");
            assert!(rows.contains(&format!(r#""conditions":["{label}"]"#)), "{label}: {rows}");
        }
    }
}

#[test]
fn a_session_id_cannot_leave_the_sessions_folder() {
    let m = start("session");
    let here = format!("127.0.0.1:{}", m.port);
    for sid in ["..", ".", "../..", "..%2F..", "a/b", "%2Fetc"] {
        let (code, body) = request(m.port, "GET", &here, &format!("/api/vars?session={sid}"), Some(&m.token));
        assert_eq!(code, 400, "session={sid} answered {code}: {body}");
    }
}

/// The Mirador servers running with `home` as their HOME.
#[cfg(target_os = "linux")]
fn servers(home: &Path) -> Vec<i64> {
    use std::os::unix::ffi::OsStrExt;
    let home_var = [b"HOME=", home.as_os_str().as_bytes()].concat();
    std::fs::read_dir("/proc").unwrap().flatten()
        .filter_map(|e| e.file_name().to_str()?.parse::<i64>().ok())
        .filter(|pid| std::fs::read(format!("/proc/{pid}/cmdline")).is_ok_and(|c| c.split(|b| *b == 0).nth(1) == Some(b"_mirador")))
        .filter(|pid| std::fs::read(format!("/proc/{pid}/environ")).is_ok_and(|e| e.split(|b| *b == 0).any(|v| v == home_var)))
        .collect()
}

/// The Mirador servers running with `home` as their HOME: macOS has no /proc, and its
/// ps shows a process's environment after its command (-E), for this user's processes,
/// everything joined by spaces. The program's path may hold spaces too (a checkout in
/// "Work Projects"), so the command is cut at " _mirador", after a path ending in corral.
#[cfg(target_os = "macos")]
fn servers(home: &Path) -> Vec<i64> {
    let out = Command::new("ps").args(["-x", "-E", "-ww", "-o", "pid=,command="]).output().unwrap();
    let home_var = format!(" HOME={} ", home.display());
    String::from_utf8_lossy(&out.stdout).lines().filter_map(|line| {
        let (pid, command) = line.trim_start().split_once(' ')?;
        let (program, rest) = command.split_once(" _mirador")?;
        (program.ends_with("/corral") && format!("{rest} ").contains(&home_var)).then(|| pid.parse().ok())?
    }).collect()
}

/// A HOME of its own, and no Mirador left running with it afterwards.
struct Home(PathBuf);

impl Drop for Home {
    fn drop(&mut self) {
        for pid in servers(&self.0) {
            let _ = Command::new("kill").args(["-9", &pid.to_string()]).status();
        }
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Mirador starts on demand (the first plot of R and of Python, the palette): callers
/// that come at the same moment share one server, the one mirador.json names, so
/// `--stop` reaches it. Before, each started its own; one exited when their shared
/// temporary file was moved, so mirador.json named a dead server and the other ran on.
#[test]
fn callers_at_the_same_time_share_one_mirador() {
    let home = Home(std::env::temp_dir().join(format!("corral-test-mirador-race-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&home.0);
    std::fs::create_dir_all(&home.0).unwrap();
    let corral = |args: &[&str]| {
        let mut c = Command::new(env!("CARGO_BIN_EXE_corral"));
        c.args(args).env_clear().env("HOME", &home.0).env("PATH", "/usr/bin:/bin").env("CORRAL_LANG", "en")
            .env("CORRAL_MIRADOR_PORT", "0").env("CORRAL_NO_TELEMETRY", "1").stdin(Stdio::null());
        c
    };
    let callers: Vec<Child> = (0..4).map(|_| corral(&["mirador", "--url"]).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap()).collect();
    let urls: Vec<String> = callers.into_iter().map(|c| {
        let out = c.wait_with_output().unwrap();
        assert!(out.status.success(), "a caller failed: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }).collect();
    assert!(urls.iter().all(|u| *u == urls[0]), "the callers got different servers: {urls:?}");
    let running = servers(&home.0);
    assert_eq!(running.len(), 1, "servers running: {running:?}");
    let info = std::fs::read_to_string(home.0.join(".local/state/corral/mirador.json")).unwrap();
    assert_eq!(field(&info, "pid").and_then(|p| p.parse::<i64>().ok()), Some(running[0]), "mirador.json names another server: {info}");
    assert!(corral(&["mirador", "--stop"]).output().unwrap().status.success());
    let end = Instant::now() + Duration::from_secs(5);
    while !servers(&home.0).is_empty() {
        assert!(Instant::now() < end, "`--stop` left {:?} running", servers(&home.0));
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// With no Mirador page open, callers that ask for its window at the same moment (R's first
/// plot and the variables pane) open one window: before, each saw no page yet and opened
/// its own. The address says where Corral will place it (fit=), so the page draws once.
#[test]
fn callers_at_the_same_time_open_one_window() {
    let home = Home(std::env::temp_dir().join(format!("corral-test-mirador-window-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&home.0);
    std::fs::create_dir_all(&home.0).unwrap();
    // The "browser" writes down each address it is asked to open. Asked for an app window
    // (--app), it gets a window of Mirador's own, the kind Corral places.
    let log = home.0.join("opened");
    let browser = home.0.join("browser.sh");
    std::fs::write(&browser, format!("#!/bin/sh\necho \"$1\" >> '{}'\n", log.display())).unwrap();
    let corral = |args: &[&str]| {
        let mut c = Command::new(env!("CARGO_BIN_EXE_corral"));
        c.args(args).env_clear().env("HOME", &home.0).env("PATH", "/usr/bin:/bin").env("CORRAL_LANG", "en")
            .env("CORRAL_MIRADOR_PORT", "0").env("CORRAL_NO_TELEMETRY", "1")
            .env("CORRAL_BROWSER", format!("sh {} --app={{url}}", browser.display())).stdin(Stdio::null());
        c
    };
    // The server first, so the callers only meet at the window.
    assert!(corral(&["mirador", "--url"]).stdout(Stdio::null()).status().unwrap().success());
    let callers: Vec<Child> = (0..4).map(|_| corral(&["mirador"]).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().unwrap()).collect();
    for c in callers {
        let out = c.wait_with_output().unwrap();
        assert!(out.status.success(), "a caller failed: {}", String::from_utf8_lossy(&out.stderr));
    }
    // The browser runs detached: give it a moment to write.
    std::thread::sleep(Duration::from_millis(800));
    let opened = std::fs::read_to_string(&log).unwrap_or_default();
    let lines: Vec<&str> = opened.lines().collect();
    assert_eq!(lines.len(), 1, "windows opened: {lines:?}");
    // The browser gets a private page that sends it on to the address.
    let page = lines[0].strip_prefix("--app=file://").unwrap_or_else(|| panic!("{}", lines[0]));
    let page = std::fs::read_to_string(page).unwrap();
    assert!(page.contains("#fit=0.5x0.85"), "{page}");
    assert!(corral(&["mirador", "--stop"]).output().unwrap().status.success());
}

/// Mirador's token, and httpgd's, reach the browser in a page only you can read, never on
/// a command line, where any user of the computer reads it (ps, /proc) for as long as the
/// browser runs. The browsers here are stand-ins, alone on the PATH, that write down their
/// arguments and stay up a moment, as a browser that has just started; meanwhile every
/// command line on the computer is searched for the token. Ubuntu's Firefox is a snap,
/// which reads no hidden folder of your HOME: its page goes in the snap's own folder.
#[cfg(target_os = "linux")]
#[test]
fn the_browser_gets_no_token_on_its_command_line() {
    use std::os::unix::fs::PermissionsExt;
    let home = Home(std::env::temp_dir().join(format!("corral-test-mirador-argv-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&home.0);
    let bin = home.0.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let argv_log = home.0.join("argv");
    let standin = |name: &str, extra: &str| {
        let path = bin.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{extra}printf '%s\\n' \"$@\" > '{}'\n/bin/sleep 1\n", argv_log.display())).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    };
    standin("google-chrome", "");
    // Ubuntu's /usr/bin/firefox is a script that runs the snap's: this one only names it,
    // so no Firefox of the computer's runs.
    standin("firefox", "# as Ubuntu's: exec /snap/bin/firefox \"$@\"\n");
    let corral = |args: &[&str], browser: &str| {
        let mut c = Command::new(env!("CARGO_BIN_EXE_corral"));
        c.args(args).env_clear().env("HOME", &home.0).env("PATH", &bin).env("CORRAL_LANG", "en")
            .env("CORRAL_MIRADOR_PORT", "0").env("CORRAL_NO_TELEMETRY", "1").env("CORRAL_BROWSER", browser).stdin(Stdio::null());
        c
    };
    let url = String::from_utf8(corral(&["mirador", "--url"], "chrome").output().unwrap().stdout).unwrap().trim().to_string();
    let token = url.split_once("token=").map(|(_, t)| t.to_string()).unwrap_or_default();
    assert!(token.len() >= 16, "Mirador's address has no token: {url}");
    let state = home.0.join(".local/state/corral");
    let session = state.join("sessions/pane-1-42");
    std::fs::create_dir_all(&session).unwrap();
    let httpgd = "http://127.0.0.1:41234/live?token=0123456789abcdefHGD";
    std::fs::write(session.join("plots-url"), format!("{httpgd}\n")).unwrap();
    // Opens with `args`; what the browser was given, and the page it was given, checked.
    let opens = |args: &[&str], browser: &str, secret: &str, page: &Path, target: &str| {
        let _ = std::fs::remove_file(&argv_log);
        let out = corral(args, browser).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let end = Instant::now() + Duration::from_millis(900);
        while Instant::now() < end {
            for entry in std::fs::read_dir("/proc").unwrap().flatten() {
                let cmdline = std::fs::read(entry.path().join("cmdline")).unwrap_or_default();
                let cmdline = String::from_utf8_lossy(&cmdline).replace('\0', " ");
                assert!(!cmdline.contains(secret), "the token is on a command line: {}", cmdline.replace(secret, "<TOKEN>"));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let argv = std::fs::read_to_string(&argv_log).unwrap_or_default();
        assert!(argv.contains(&format!("file://{}", page.display())), "the browser got {argv}");
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(page), mode(page.parent().unwrap())), (0o600, 0o700), "{}", page.display());
        let html = std::fs::read_to_string(page).unwrap();
        assert!(html.contains(&format!("location.replace(\"{target}")), "{html}");
    };
    let port = url.split(':').nth(2).and_then(|p| p.split('/').next()).unwrap();
    let mirador_page = state.join(format!("open/127.0.0.1-{port}.html"));
    opens(&["mirador", "--open"], "chrome", &token, &mirador_page, &url);
    // R with httpgd as its viewer asks for its session's page by the session's name.
    opens(&["open", "--plots", "pane-1-42"], "chrome", "0123456789abcdefHGD", &state.join("open/127.0.0.1-41234.html"), httpgd);
    opens(&["mirador", "--open"], "firefox", &token, &home.0.join(format!("snap/firefox/common/corral/127.0.0.1-{port}.html")), &url);
    assert!(corral(&["mirador", "--stop"], "chrome").output().unwrap().status.success());
}

/// When the page can't be written, no browser opens and Corral says why: on stderr, and
/// when that goes nowhere (R starts it so, for a plot), in a desktop notice too. The token
/// is in neither. Checked with a stand-in browser and notify-send, alone on the PATH.
#[cfg(target_os = "linux")]
#[test]
fn without_its_page_no_browser_opens_and_corral_says_why() {
    use std::os::unix::fs::PermissionsExt;
    let home = Home(std::env::temp_dir().join(format!("corral-test-mirador-nopage-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&home.0);
    let (bin, state) = (home.0.join("bin"), home.0.join(".local/state/corral"));
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(state.join("open"), "a file where the pages' folder goes").unwrap();
    for name in ["google-chrome", "notify-send"] {
        let path = bin.join(name);
        std::fs::write(&path, format!("#!/bin/sh\nprintf '%s\\n' \"$@\" >> '{}'\n", home.0.join(name).with_extension("log").display())).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let open = |stderr: Stdio| {
        let mut c = Command::new(env!("CARGO_BIN_EXE_corral"));
        c.args(["open", "http://127.0.0.1:9/live?token=0123456789abcdefNOPAGE"]).env_clear().env("HOME", &home.0)
            .env("PATH", &bin).env("DISPLAY", ":0").env("CORRAL_LANG", "en").env("CORRAL_NO_TELEMETRY", "1")
            .env("CORRAL_BROWSER", "chrome").stdin(Stdio::null()).stdout(Stdio::null()).stderr(stderr);
        c.output().unwrap()
    };
    let log = |name: &str| {
        std::thread::sleep(Duration::from_millis(300)); // the notifier runs detached
        std::fs::read_to_string(home.0.join(name).with_extension("log")).unwrap_or_default()
    };
    // Read: stderr says why, and nothing else.
    let printed = String::from_utf8_lossy(&open(Stdio::piped()).stderr).to_string();
    assert!(printed.contains("Couldn't write the page that opens it in the browser"), "{printed}");
    assert!(!printed.contains("NOPAGE"), "{printed}");
    assert_eq!((log("google-chrome"), log("notify-send")), (String::new(), String::new()));
    // Thrown away: a desktop notice says it.
    open(Stdio::null());
    let notice = log("notify-send");
    assert!(notice.contains("Couldn't open the browser") && notice.contains("Couldn't write the page"), "{notice}");
    assert!(!notice.contains("NOPAGE"), "{notice}");
    assert_eq!(log("google-chrome"), "", "a browser opened");
}

#[test]
fn its_address_file_is_private() {
    use std::os::unix::fs::PermissionsExt;
    let m = start("private");
    let mode = std::fs::metadata(m.home.join(".local/state/corral/mirador.json")).unwrap().permissions().mode();
    assert_eq!(mode & 0o077, 0, "mirador.json holds the token: {mode:o}");
}

/// A herdr of the test's: a socket at `sock` that writes down each request it is sent and
/// answers as herdr does when it works; a popup asked while the flag is false, as herdr
/// does for a plugin from before the popup.
#[cfg(target_os = "linux")]
fn fake_herdr(sock: &Path) -> (std::sync::Arc<std::sync::Mutex<Vec<String>>>, std::sync::Arc<std::sync::atomic::AtomicBool>) {
    use std::io::{BufRead, BufReader};
    use std::os::unix::net::UnixListener;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    let listener = UnixListener::bind(sock).unwrap();
    let sent = Arc::new(Mutex::new(Vec::<String>::new()));
    let popups = Arc::new(AtomicBool::new(true));
    let (kept, opens) = (sent.clone(), popups.clone());
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut line = String::new();
            let _ = BufReader::new(&stream).read_line(&mut line);
            let refused = line.contains("\"plugin.pane.open\"") && !opens.load(Ordering::SeqCst);
            kept.lock().unwrap().push(line);
            let reply: &[u8] = if refused { b"{\"id\":\"corral\",\"error\":{\"code\":\"plugin_pane_open_failed\",\"message\":\"no entrypoint problem\"}}\n" }
                               else { b"{\"id\":\"corral\",\"result\":{}}\n" };
            let _ = stream.write_all(reply);
        }
    });
    (sent, popups)
}

/// From the palette with no browser, a popup gives Mirador's address, token and all. It
/// opens over herdr's socket, which only you can reach: herdr's CLI would have the address
/// on its command line, where any user of the computer reads it (`ps`). When herdr can't
/// open the popup, a toast takes its place: that toast and herdr's log (what the action
/// prints) have the address without the token. herdr here is a socket of the test's that
/// writes down what it is sent, and a stand-in for its CLI, alone on the PATH, that writes
/// down its arguments.
#[cfg(target_os = "linux")]
#[test]
fn with_no_browser_the_token_stays_out_of_herdrs_log_toasts_and_command_line() {
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::Ordering;
    let home = Home(std::env::temp_dir().join(format!("corral-test-mirador-nobrowser-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&home.0);
    // A PATH with herdr's stand-in alone: no browser, no xdg-open. It answers as herdr does
    // when what it is asked works, so a popup asked of it would open.
    let bin = home.0.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let herdr = bin.join("herdr");
    std::fs::write(&herdr, "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$HOME/herdr-argv\"\nprintf '{\"result\":{}}\\n'\n").unwrap();
    std::fs::set_permissions(&herdr, std::fs::Permissions::from_mode(0o755)).unwrap();
    let sock = home.0.join("herdr.sock");
    let (sent, popups) = fake_herdr(&sock);
    let corral = |args: &[&str]| {
        let mut c = Command::new(env!("CARGO_BIN_EXE_corral"));
        c.args(args).env_clear().env("HOME", &home.0).env("PATH", &bin).env("CORRAL_LANG", "en")
            .env("CORRAL_MIRADOR_PORT", "0").env("CORRAL_NO_TELEMETRY", "1").stdin(Stdio::null());
        c
    };
    // The server first, from a terminal, so only the palette's action meets herdr.
    let url = String::from_utf8(corral(&["mirador", "--url"]).output().unwrap().stdout).unwrap().trim().to_string();
    let token = url.split_once("token=").map(|(_, t)| t.to_string()).unwrap_or_default();
    assert!(token.len() >= 16, "Mirador's address has no token: {url}");
    // A command herdr runs for the plugin, its output going to herdr's log: what it printed
    // (stdout, stderr), checked for `secret`, and what herdr was sent over its socket.
    let palette = |args: &[&str], browser: &str, secret: &str| {
        let out = corral(args).env("HERDR_ENV", "1").env("HERDR_PLUGIN_ID", "corral")
            .env("HERDR_SOCKET_PATH", &sock).env("CORRAL_BROWSER", browser).output().unwrap();
        let (stdout, stderr) = (String::from_utf8_lossy(&out.stdout).to_string(), String::from_utf8_lossy(&out.stderr).to_string());
        assert!(out.status.success(), "{stdout}{stderr}");
        assert!(!stdout.contains(secret) && !stderr.contains(secret), "the token went to herdr's log: {stdout}{stderr}");
        // herdr's CLI, whose arguments any user of the computer reads, never has it.
        let argv = std::fs::read_to_string(home.0.join("herdr-argv")).unwrap_or_default();
        assert!(!argv.contains(secret), "the token was on herdr's command line: {argv}");
        assert!(!argv.contains("plugin pane open"), "a popup opened with herdr's CLI: {argv}");
        (stdout, stderr, std::mem::take(&mut *sent.lock().unwrap()))
    };
    // The palette's "Mirador: open it in the browser".
    let open = || {
        let (stdout, stderr, sent) = palette(&["mirador", "--open"], "", &token);
        let printed = format!("{stdout}{stderr}");
        assert!(printed.contains("No browser found: Open this address in yours: http://127.0.0.1:") && printed.contains("token=…"), "{printed}");
        sent
    };
    // herdr opens the popup: its text, the address whole, goes over the socket, and no toast.
    let asked = open();
    let popup: Vec<&String> = asked.iter().filter(|r| r.contains("\"plugin.pane.open\"")).collect();
    assert_eq!(popup.len(), 1, "herdr was sent: {asked:?}");
    assert!(popup[0].contains("\"entrypoint\":\"problem\"") && popup[0].contains("Open this address in yours: http://127.0.0.1:")
            && popup[0].contains(&format!("token={token}")), "{}", popup[0]);
    assert!(!asked.iter().any(|r| r.contains("notification.show")), "{asked:?}");
    // herdr can't open it: a toast in its place, without the token.
    popups.store(false, Ordering::SeqCst);
    let asked = open();
    let toast: Vec<&String> = asked.iter().filter(|r| r.contains("notification.show")).collect();
    assert_eq!(toast.len(), 1, "herdr was sent: {asked:?}");
    assert!(toast[0].contains("token=…") && toast[0].contains("corral mirador --url"), "{}", toast[0]);
    assert!(asked.iter().all(|r| r.contains("\"plugin.pane.open\"") || !r.contains(&token)), "the token went to herdr: {asked:?}");
    // A session's httpgd page, which R asks for by the session's name: its toast names the
    // command that gives that page whole, not Mirador's.
    let session = home.0.join(".local/state/corral/sessions/pane-1-42");
    std::fs::create_dir_all(&session).unwrap();
    std::fs::write(session.join("plots-url"), "http://127.0.0.1:41234/live?token=0123456789abcdefHGD\n").unwrap();
    let (_, _, asked) = palette(&["open", "--plots", "pane-1-42"], "", "0123456789abcdefHGD");
    let toast: Vec<&String> = asked.iter().filter(|r| r.contains("notification.show")).collect();
    assert_eq!(toast.len(), 1, "herdr was sent: {asked:?}");
    assert!(toast[0].contains("41234/live?token=…") && toast[0].contains("`corral open --plots pane-1-42`") && !toast[0].contains("mirador"), "{}", toast[0]);
    assert!(asked.iter().all(|r| r.contains("\"plugin.pane.open\"") || !r.contains("0123456789abcdefHGD")), "the token went to herdr: {asked:?}");
    // CORRAL_BROWSER=print: the address alone, without its token, and no popup or toast;
    // beside it, herdr's log says where to get it whole.
    let (stdout, stderr, asked) = palette(&["mirador", "--open"], "print", &token);
    assert_eq!(stdout.lines().filter(|l| l.contains("token=")).collect::<Vec<_>>(), [url.replace(&token, "…").as_str()], "{stdout}");
    assert!(stderr.contains("`corral mirador --url` in a terminal gives it whole"), "{stderr}");
    assert!(asked.iter().all(|r| !r.contains("\"plugin.pane.open\"") && !r.contains("notification.show")), "herdr was sent: {asked:?}");
    assert!(corral(&["mirador", "--stop"]).output().unwrap().status.success());
}

/// R opens its plot viewer (httpgd's page, or Mirador) with the output thrown away: with
/// no browser, the address went nowhere. Inside herdr the popup gives it whole, over
/// herdr's socket; outside herdr, or when the popup can't open, a desktop notice has it
/// without its token and names the command that gives it whole. With its stdout read, it
/// is printed as before, and nothing opens. Checked with a socket for herdr and a stand-in notify-send.
#[cfg(target_os = "linux")]
#[test]
fn with_no_browser_r_still_gets_its_plots_address() {
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::Ordering;
    let home = Home(std::env::temp_dir().join(format!("corral-test-mirador-rviewer-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&home.0);
    let bin = home.0.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let notices = home.0.join("notify-send.log");
    std::fs::write(bin.join("notify-send"), format!("#!/bin/sh\nprintf '%s\\n' \"$@\" >> '{}'\n", notices.display())).unwrap();
    std::fs::set_permissions(bin.join("notify-send"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let sock = home.0.join("herdr.sock");
    let (sent, popups) = fake_herdr(&sock);
    let session = home.0.join(".local/state/corral/sessions/pane-1-42");
    std::fs::create_dir_all(&session).unwrap();
    let token = "0123456789abcdefRVIEWER";
    std::fs::write(session.join("plots-url"), format!("http://127.0.0.1:41234/live?token={token}\n")).unwrap();
    // As R runs it: `corral open --plots SESSION`, its output thrown away. What herdr was
    // sent, and the desktop notices shown.
    let open = |herdr: bool, stdout: Stdio, stderr: Stdio| {
        let _ = std::fs::remove_file(&notices);
        let mut c = Command::new(env!("CARGO_BIN_EXE_corral"));
        c.args(["open", "--plots", "pane-1-42"]).env_clear().env("HOME", &home.0).env("PATH", &bin).env("DISPLAY", ":0")
            .env("CORRAL_LANG", "en").env("CORRAL_NO_TELEMETRY", "1").env("HERDR_SOCKET_PATH", &sock)
            .stdin(Stdio::null()).stdout(stdout).stderr(stderr);
        if herdr {
            c.env("HERDR_ENV", "1");
        }
        let out = c.output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        std::thread::sleep(Duration::from_millis(300)); // the notifier runs detached
        let notice = std::fs::read_to_string(&notices).unwrap_or_default();
        assert!(!notice.contains(token), "the token went to a desktop notice: {notice}");
        (String::from_utf8_lossy(&out.stdout).to_string(), std::mem::take(&mut *sent.lock().unwrap()), notice)
    };
    // Inside herdr: the popup, with the address whole; no notice.
    let (_, asked, notice) = open(true, Stdio::null(), Stdio::null());
    let popup: Vec<&String> = asked.iter().filter(|r| r.contains("\"plugin.pane.open\"")).collect();
    assert_eq!(popup.len(), 1, "herdr was sent: {asked:?}");
    assert!(popup[0].contains("\"entrypoint\":\"problem\"") && popup[0].contains("No browser found")
            && popup[0].contains(&format!("41234/live?token={token}")), "{}", popup[0]);
    assert_eq!(notice, "");
    // herdr can't open it: a desktop notice, without the token, naming the command.
    popups.store(false, Ordering::SeqCst);
    let (_, asked, notice) = open(true, Stdio::null(), Stdio::null());
    assert!(asked.iter().all(|r| !r.contains("notification.show")), "{asked:?}");
    assert!(notice.contains("No browser found") && notice.contains("41234/live?token=…")
            && notice.contains("`corral open --plots pane-1-42` in a terminal gives it whole"), "{notice}");
    // Outside herdr: the notice, and herdr isn't asked.
    let (_, asked, notice) = open(false, Stdio::null(), Stdio::null());
    assert!(asked.is_empty() && notice.contains("41234/live?token=…"), "{asked:?} {notice}");
    // Read, all of it or only stdout (`url=$(corral open --plots S 2>/dev/null)`): printed
    // whole, as before, and nothing else.
    popups.store(true, Ordering::SeqCst);
    for stderr in [Stdio::piped(), Stdio::null()] {
        let (stdout, asked, notice) = open(true, Stdio::piped(), stderr);
        assert_eq!(stdout.trim(), format!("http://127.0.0.1:41234/live?token={token}"));
        assert!(asked.is_empty() && notice.is_empty(), "{asked:?} {notice}");
    }
}

/// The Database tab finds the project's connections from the folder it was opened in, and the
/// page gets their names, never the user or the password. Needs no PostgreSQL and no DuckDB.
/// The Files tab: the data files of the project a session is in, one of them opened as a
/// table and read again once it changed; and nothing listed without a project.
#[test]
fn the_files_tab_lists_the_projects_data_and_opens_it() {
    let m = start("files");
    let host = format!("127.0.0.1:{}", m.port);
    let get = |path: &str| request(m.port, "GET", &host, path, Some(&m.token));
    let post = |path: &str, body: &str| request_with(m.port, "POST", &host, path, Some(&m.token), Some(body));
    assert!(get("/api/files?session=none").1.contains(r#""files":[]"#));

    let proj = m.home.join("proj");
    std::fs::create_dir_all(proj.join("data")).unwrap();
    std::fs::create_dir_all(proj.join(".git")).unwrap();
    std::fs::write(proj.join("data/visits.csv"), "id,region\n1,North\n").unwrap();
    std::fs::write(proj.join("package.json"), "{}").unwrap();
    assert_eq!(post("/api/db/open", &format!(r#"{{"dir": "{}", "tab": "files"}}"#, proj.join("data").display())).0, 200);
    assert!(get("/api/state").1.contains(r#""tab":"files""#));
    let (code, files) = get("/api/files?session=none");
    assert_eq!(code, 200, "{files}");
    assert!(files.contains("data/visits.csv") && !files.contains("package.json"), "{files}");

    let file = proj.join("data/visits.csv");
    let open = |file: &Path| post("/api/files/open", &format!(r#"{{"path": "{}"}}"#, file.display()));
    assert_ne!(open(&proj.join("data/gone.csv")).0, 200);
    std::fs::write(proj.join("data/no.xlsx"), "nothing").unwrap();
    let (code, no) = open(&proj.join("data/no.xlsx"));
    assert!(code != 200 && no.contains("not an Excel workbook"), "{code} {no}");
    let (code, opened) = open(&file);
    assert_eq!(code, 200, "{opened}");
    assert!(!get("/api/state").1.contains("visits.csv"), "it took a tab of its own");
    let Some(duckdb) = duckdb_under_test() else { return };
    let bin = m.home.join(".local/share/corral/tools/bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::os::unix::fs::symlink(&duckdb, bin.join("duckdb")).unwrap();
    let rows = |opened: &str| get(&format!("/api/table/rows?id={}", field(opened, "id").unwrap())).1;
    assert!(rows(&opened).contains("North"), "{}", rows(&opened));
    std::fs::write(&file, "id,region,n\n1,South,2\n").unwrap();
    let again = rows(&open(&file).1);
    assert!(again.contains("South") && again.contains(r#""n""#), "{again}");
    // A tab left open shows what the file has now, its columns too.
    let tab = open(&file).1;
    assert!(rows(&tab).contains("South"));
    std::fs::write(&file, "id,town\n1,Westport\n").unwrap();
    assert!(rows(&tab).contains("Westport"), "{}", rows(&tab));
    // The name a browser gives a second download isn't a pattern for the first one's.
    std::fs::write(proj.join("data/d1.csv"), "v\nfirst\n").unwrap();
    std::fs::write(proj.join("data/d[1].csv"), "v\nsecond\n").unwrap();
    let second = rows(&open(&proj.join("data/d[1].csv")).1);
    assert!(second.contains("second") && !second.contains("first"), "{second}");
    // A NUL in a filter is an error, not a wait without end.
    let nul = get(&format!("/api/table/rows?id={}&filters=%5B%7B%22eq%22%3A%22town%22%2C%22value%22%3A%22a%5Cu0000b%22%7D%5D", field(&tab, "id").unwrap()));
    assert!(nul.0 == 400 && nul.1.contains("NUL"), "{nul:?}");
    assert!(rows(&tab).contains("Westport"));
}

#[test]
fn the_database_tab_shows_connections_without_their_secrets() {
    let m = start("database");
    let project = m.home.join("project");
    std::fs::create_dir_all(project.join("scripts")).unwrap();
    std::fs::write(project.join(".env"), "DB_HOST=db.example\nDB_NAME=clinic\nDB_USER=someone\nDB_PASSWORD=hunter2\n").unwrap();
    std::fs::write(m.home.join(".Renviron"), "OTHER_DB_HOST=other.example\nOTHER_DB_PASSWORD=hunter3\n").unwrap();
    let host = format!("127.0.0.1:{}", m.port);
    let body = format!("{{\"dir\":\"{}\"}}", project.join("scripts").display());
    // Without the token, nothing: neither the folder nor the connections.
    assert_eq!(request_with(m.port, "POST", &host, "/api/db/open", None, Some(&body)).0, 403);
    assert_eq!(request(m.port, "GET", &host, "/api/db/connections", None).0, 403);
    let (code, before) = request(m.port, "GET", &host, "/api/state", Some(&m.token));
    assert!(code == 200 && before.contains("\"seq\":0"), "{before}");
    assert_eq!(request_with(m.port, "POST", &host, "/api/db/open", Some(&m.token), Some(&body)).0, 200);
    assert!(request(m.port, "GET", &host, "/api/state", Some(&m.token)).1.contains("\"seq\":1"));

    let (code, found) = request(m.port, "GET", &host, "/api/db/connections", Some(&m.token));
    assert_eq!(code, 200);
    for shown in ["\"DB\"", "clinic", "db.example", "OTHER_DB", "~/.Renviron"] {
        assert!(found.contains(shown), "{shown} isn't in {found}");
    }
    for secret in ["hunter2", "hunter3", "someone"] {
        assert!(!found.contains(secret), "{secret} reached the page: {found}");
    }
    let (code, lost) = request(m.port, "GET", &host, "/api/db/rows?id=nope", Some(&m.token));
    assert!(code == 400 && lost.contains("\"need\":\"view\""), "{lost}");
}
