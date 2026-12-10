//! The door to Quarto's preview. Quarto's preview server has no token: on a port of
//! 127.0.0.1, any user of the computer, and any web page that finds the port, could read
//! the rendered document, values included, or have it rendered again. So Corral has
//! Quarto listen on a Unix socket in a folder only you can open (SHIM, which Quarto's
//! Deno loads before Quarto, puts it there), and opens this door on 127.0.0.1 in front
//! of it, closed as Mirador is: a 96-bit token compared in constant time, and the Host
//! check against DNS rebinding. The token comes once, in the address Corral opens; the
//! door answers it with a cookie for its own port (HttpOnly, SameSite=Strict) and sends
//! the browser on without it, so the page's own requests (its files, the WebSocket that
//! reloads it) carry the cookie. Each request goes to Quarto on a connection of its own,
//! so nothing passes unchecked; only a WebSocket, once let in, stays open both ways.

use crate::env;
use crate::i18n::tr;
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// What Quarto's Deno runs before Quarto (`--preload`, Deno 2.4 and later: Quarto 1.9
/// and later): the first server Quarto opens on a port, its preview's, opens on the Unix
/// socket CORRAL_PREVIEW_SOCKET names instead. Anything else Quarto serves stays as it is.
pub(crate) const SHIM: &str = r#"// Corral: Quarto's preview listens on a private Unix socket, not on a port.
const socket = Deno.env.get("CORRAL_PREVIEW_SOCKET");
const serve = Deno.serve;
let taken = false;
Deno.serve = function (options, handler) {
  if (!socket || taken || typeof options !== "object" || options === null || options.port === undefined) {
    return serve.apply(this, arguments);
  }
  taken = true;
  const { port, hostname, onListen, ...rest } = options;
  rest.path = socket;
  rest.onListen = () => {};
  return handler === undefined ? serve.call(this, rest) : serve.call(this, rest, handler);
};
"#;

/// The door: its port on 127.0.0.1, its token, Quarto's socket behind it, and how many
/// connections it is answering.
pub(crate) struct Door {
    pub(crate) port: u16,
    token: String,
    socket: PathBuf,
    open: AtomicUsize,
}

/// The most connections the door answers at once: a page loads its files on six or so,
/// and each window of it keeps one for its reloads. More are closed as they come, so
/// connections that never finish asking (anyone on the machine can open them, token or
/// not) can't exhaust the threads and end the preview.
const MOST: usize = 128;

/// How long a connection has to send its request's head, whole: one byte now and then
/// doesn't keep it open.
const HEAD_TIME: Duration = Duration::from_secs(10);

impl Door {
    /// Open the door to the Quarto that listens on `socket`, on a free port of 127.0.0.1.
    /// It lets people in for as long as this process runs.
    pub(crate) fn open(socket: &Path) -> Result<Arc<Door>, String> {
        // net: local: the door to Quarto's preview, on 127.0.0.1
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .map_err(|e| trf!("couldn't open a port for the preview: {e}", "no pude abrir un puerto para la vista previa: {e}"))?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let door = Arc::new(Door { port, token: env::secret_hex(12)?, socket: socket.to_path_buf(), open: AtomicUsize::new(0) });
        let shared = door.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                if shared.open.fetch_add(1, Ordering::AcqRel) >= MOST {
                    shared.open.fetch_sub(1, Ordering::AcqRel);
                    continue;
                }
                let door = shared.clone();
                // A thread that can't be made leaves the connection closed: never a panic,
                // which would end the preview.
                let made = std::thread::Builder::new().spawn(move || {
                    pass(stream, &door);
                    door.open.fetch_sub(1, Ordering::AcqRel);
                });
                if made.is_err() {
                    shared.open.fetch_sub(1, Ordering::AcqRel);
                }
            }
        });
        Ok(door)
    }

    /// The address that lets a browser in: Quarto's first page (`path`, as in the address
    /// Quarto prints), with the token.
    pub(crate) fn address(&self, path: &str) -> String {
        let path = if path.starts_with('/') { path.to_string() } else { format!("/{path}") };
        let sep = if path.contains('?') { '&' } else { '?' };
        format!("http://127.0.0.1:{}{path}{sep}token={}", self.port, self.token)
    }
}

/// The cookie that carries the token after the first page: one per door, since a
/// browser gives a host's cookies to all its ports.
fn cookie_name(port: u16) -> String {
    format!("corral-preview-{port}")
}

/// What the door does with a request.
#[derive(Debug, PartialEq)]
enum Verdict {
    /// Not from your browser's page: refused, with this status.
    Refuse(u16),
    /// The address with the token: the cookie, and a page that goes on to this address,
    /// the same without the token.
    Welcome(String),
    /// Through to Quarto: the head to send, whether it is a WebSocket's (which then stays
    /// open both ways), and how long its body is.
    Pass { head: String, upgrade: bool, length: usize },
}

/// A request's head: its first line, and its headers as they came (names compared in
/// any case).
struct Head<'a> {
    line: &'a str,
    headers: Vec<(&'a str, &'a str)>,
}

impl<'a> Head<'a> {
    fn parse(text: &'a str) -> Option<Head<'a>> {
        let mut lines = text.split("\r\n");
        let line = lines.next()?;
        let headers = lines.filter(|l| !l.is_empty()).map(|l| l.split_once(':').map(|(k, v)| (k.trim(), v.trim())))
            .collect::<Option<Vec<_>>>()?;
        Some(Head { line, headers })
    }

    /// Every value of the header `name`.
    fn all(&self, name: &str) -> impl Iterator<Item = &'a str> + '_ {
        let name = name.to_string();
        self.headers.iter().filter(move |(k, _)| k.eq_ignore_ascii_case(&name)).map(|(_, v)| *v)
    }

    fn get(&self, name: &str) -> Option<&'a str> {
        self.all(name).next()
    }
}

/// What the door does with the request whose head is `text`, for the door on `port`
/// with `token`. Only a request to the door by name (Host 127.0.0.1:PORT or
/// localhost:PORT, never another name that leads here), from no other site (Origin, when
/// there is one), with the token: in the address, or in the door's cookie.
fn judge(text: &str, port: u16, token: &str) -> Verdict {
    let Some(head) = Head::parse(text) else { return Verdict::Refuse(400) };
    let mut parts = head.line.split(' ');
    let (Some(method), Some(target), Some(version), None) = (parts.next(), parts.next(), parts.next(), parts.next()) else {
        return Verdict::Refuse(400);
    };
    if !target.starts_with('/') || !version.starts_with("HTTP/1.") {
        return Verdict::Refuse(400);
    }
    let ours = |authority: &str| {
        let a = authority.to_ascii_lowercase();
        a == format!("127.0.0.1:{port}") || a == format!("localhost:{port}")
    };
    if head.all("host").count() != 1 || !head.get("host").is_some_and(ours) {
        return Verdict::Refuse(403);
    }
    if let Some(origin) = head.get("origin") {
        if !origin.to_ascii_lowercase().strip_prefix("http://").is_some_and(ours) {
            return Verdict::Refuse(403);
        }
    }
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let mut given = None;
    let rest: Vec<&str> = query.split('&').filter(|p| !p.is_empty()).filter(|p| match p.split_once('=') {
        Some(("token", t)) => {
            given = Some(t);
            false
        }
        _ => true,
    }).collect();
    if let Some(t) = given {
        if !crate::mirador::same(t, token) {
            return Verdict::Refuse(403);
        }
        return Verdict::Welcome(if rest.is_empty() { path.to_string() } else { format!("{path}?{}", rest.join("&")) });
    }
    let name = cookie_name(port);
    let mut others = Vec::new();
    let mut known = false;
    for pair in head.all("cookie").flat_map(|c| c.split(';')).map(str::trim).filter(|p| !p.is_empty()) {
        match pair.split_once('=') {
            Some((k, v)) if k == name => known |= crate::mirador::same(v, token),
            _ => others.push(pair),
        }
    }
    if !known {
        return Verdict::Refuse(403);
    }
    // A body only by its length: a request in chunks isn't one a page of Quarto's sends.
    if head.get("transfer-encoding").is_some() {
        return Verdict::Refuse(400);
    }
    let Ok(length) = head.get("content-length").map_or(Ok(0), |l| l.parse::<usize>()) else { return Verdict::Refuse(400) };
    let upgrade = head.get("upgrade").is_some_and(|u| u.eq_ignore_ascii_case("websocket"))
        && head.all("connection").any(|c| c.split(',').any(|t| t.trim().eq_ignore_ascii_case("upgrade")));
    // Quarto gets the request as it came, but for the token, and one request a
    // connection: each is judged here.
    let mut out = format!("{method} {target} {version}\r\n");
    for (k, v) in &head.headers {
        let drop = k.eq_ignore_ascii_case("cookie")
            || (!upgrade && ["connection", "keep-alive", "proxy-connection"].iter().any(|h| k.eq_ignore_ascii_case(h)));
        if !drop {
            out += &format!("{k}: {v}\r\n");
        }
    }
    if !others.is_empty() {
        out += &format!("Cookie: {}\r\n", others.join("; "));
    }
    if !upgrade {
        out += "Connection: close\r\n";
    }
    out += "\r\n";
    Verdict::Pass { head: out, upgrade, length }
}

/// The head of a request, and what came after it, as read so far. None when the
/// connection ends first, its head is too long, or it isn't whole `within` (HEAD_TIME).
fn read_head(stream: &mut TcpStream, within: Duration) -> Option<(String, Vec<u8>)> {
    let until = Instant::now() + within;
    let mut raw = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        let left = until.checked_duration_since(Instant::now()).filter(|d| !d.is_zero())?;
        stream.set_read_timeout(Some(left)).ok()?;
        let n = stream.read(&mut buf).ok()?;
        if n == 0 {
            return None;
        }
        raw.extend_from_slice(&buf[..n]);
        if let Some(end) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8(raw[..end].to_vec()).ok()?;
            return Some((head, raw[end + 4..].to_vec()));
        }
        if raw.len() > 65536 {
            return None;
        }
    }
}

/// Answer one connection to the door.
fn pass(mut client: TcpStream, door: &Door) {
    // Each piece of Quarto's answer goes as it comes, not held back for the one before.
    let _ = client.set_nodelay(true);
    let Some((head, mut body)) = read_head(&mut client, HEAD_TIME) else { return };
    let _ = client.set_read_timeout(Some(HEAD_TIME));
    match judge(&head, door.port, &door.token) {
        Verdict::Refuse(code) => {
            let why = if code == 403 {
                tr("Corral: this preview opens with corral preview (or the palette, ctrl+b space)",
                   "Corral: esta vista previa se abre con corral preview (o la paleta, ctrl+b space)")
            } else {
                tr("Corral: a request the preview doesn't take", "Corral: una solicitud que la vista previa no acepta")
            };
            reply(&mut client, code, "text/plain; charset=utf-8", &[], why.as_bytes());
        }
        Verdict::Welcome(target) => {
            // A JSON string is a JavaScript one; with < escaped, </script> can't end the script.
            let to = crate::json::Value::from(target.as_str()).to_json().replace('<', "\\u003c");
            let page = format!("<!doctype html>\n<meta charset=\"utf-8\">\n<title>Corral</title>\n<script>location.replace({to})</script>\n");
            let cookie = format!("{}={}; Path=/; HttpOnly; SameSite=Strict", cookie_name(door.port), door.token);
            reply(&mut client, 200, "text/html; charset=utf-8", &[("Set-Cookie", &cookie)], page.as_bytes());
        }
        Verdict::Pass { head, upgrade, length } => {
            let Ok(mut quarto) = UnixStream::connect(&door.socket) else {
                let why = tr("Corral: Quarto's preview isn't answering", "Corral: la vista previa de Quarto no responde");
                reply(&mut client, 502, "text/plain; charset=utf-8", &[], why.as_bytes());
                return;
            };
            if !upgrade {
                body.truncate(length);
            }
            if quarto.write_all(head.as_bytes()).and_then(|_| quarto.write_all(&body)).is_err() {
                return;
            }
            if upgrade {
                // A WebSocket (the one that reloads the page): both ways, as long as it lasts.
                let _ = client.set_read_timeout(None);
                let (Ok(mut from_client), Ok(mut to_quarto)) = (client.try_clone(), quarto.try_clone()) else { return };
                let up = std::thread::spawn(move || {
                    let _ = std::io::copy(&mut from_client, &mut to_quarto);
                    let _ = to_quarto.shutdown(Shutdown::Write);
                });
                let _ = std::io::copy(&mut quarto, &mut client);
                let _ = client.shutdown(Shutdown::Both);
                let _ = up.join();
                return;
            }
            let rest = length.saturating_sub(body.len()) as u64;
            if rest > 0 && std::io::copy(&mut (&client).take(rest), &mut quarto).is_err() {
                return;
            }
            relay(&mut quarto, &mut client);
        }
    }
}

/// Quarto's answer, on to the browser as it comes, in 64 KB steps: a page's styles
/// and scripts run to hundreds of KB.
fn relay(from: &mut UnixStream, to: &mut TcpStream) {
    let mut buf = vec![0u8; 65536];
    loop {
        match from.read(&mut buf) {
            Ok(0) | Err(_) => return,
            Ok(n) => {
                if to.write_all(&buf[..n]).is_err() {
                    return;
                }
            }
        }
    }
}

fn reply(stream: &mut TcpStream, code: u16, kind: &str, extra: &[(&str, &str)], body: &[u8]) {
    let reason = match code { 200 => "OK", 400 => "Bad Request", 403 => "Forbidden", _ => "Bad Gateway" };
    let mut head = format!("HTTP/1.1 {code} {reason}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: no-store\r\n\
                            Referrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n", body.len());
    for (k, v) in extra {
        head += &format!("{k}: {v}\r\n");
    }
    head += "\r\n";
    let _ = stream.write_all(head.as_bytes()).and_then(|_| stream.write_all(body));
}

/// Ask the Quarto that listens on `socket` to render its document again, at its
/// /quarto-render/ address (RStudio asks the same way); the browser reloads when it's done.
pub(crate) fn render_again(socket: &Path) -> Result<(), String> {
    let mut s = UnixStream::connect(socket).map_err(|e| e.to_string())?;
    let _ = s.set_read_timeout(Some(Duration::from_secs(10)));
    s.write_all(b"GET /quarto-render/ HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n").map_err(|e| e.to_string())?;
    let mut head = [0u8; 64];
    let n = s.read(&mut head).map_err(|e| e.to_string())?;
    let head = String::from_utf8_lossy(&head[..n]);
    let status = head.lines().next().unwrap_or("").to_string();
    if status.split_whitespace().nth(1) == Some("200") { Ok(()) } else { Err(status) }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "0123456789abcdef01234567";

    fn head(lines: &[&str]) -> String {
        lines.join("\r\n")
    }

    /// Only the door's own address, from no other site: a web page that renames
    /// 127.0.0.1 (DNS rebinding) or sends a request from elsewhere gets nothing.
    #[test]
    fn only_the_doors_own_name_and_site_get_in() {
        let cookie = format!("Cookie: corral-preview-4000={TOKEN}");
        for host in ["Host: 127.0.0.1:4000", "Host: localhost:4000", "Host: LOCALHOST:4000"] {
            assert!(matches!(judge(&head(&["GET / HTTP/1.1", host, &cookie]), 4000, TOKEN), Verdict::Pass { .. }), "{host}");
        }
        for host in ["Host: evil.example:4000", "Host: 127.0.0.1:4001", "Host: 127.0.0.1", "Host: [::1]:4000"] {
            assert_eq!(judge(&head(&["GET / HTTP/1.1", host, &cookie]), 4000, TOKEN), Verdict::Refuse(403), "{host}");
        }
        assert_eq!(judge(&head(&["GET / HTTP/1.1", &cookie]), 4000, TOKEN), Verdict::Refuse(403));
        assert_eq!(judge(&head(&["GET / HTTP/1.1", "Host: localhost:4000", "Host: evil.example:4000", &cookie]), 4000, TOKEN), Verdict::Refuse(403));
        for origin in ["Origin: http://127.0.0.1:4000", "Origin: http://localhost:4000"] {
            assert!(matches!(judge(&head(&["GET / HTTP/1.1", "Host: 127.0.0.1:4000", origin, &cookie]), 4000, TOKEN), Verdict::Pass { .. }), "{origin}");
        }
        for origin in ["Origin: https://evil.example", "Origin: null", "Origin: http://127.0.0.1:4001"] {
            assert_eq!(judge(&head(&["GET / HTTP/1.1", "Host: 127.0.0.1:4000", origin, &cookie]), 4000, TOKEN), Verdict::Refuse(403), "{origin}");
        }
    }

    /// The token, once in the address, becomes the door's cookie, and the page goes on
    /// without it; after that, the cookie lets each request in. A wrong or missing one,
    /// or another door's, doesn't.
    #[test]
    fn the_token_lets_in_once_and_the_cookie_after() {
        let ask = |target: &str, extra: &[&str]| {
            let line = format!("GET {target} HTTP/1.1");
            let mut lines = vec![line.as_str(), "Host: 127.0.0.1:4000"];
            lines.extend_from_slice(extra);
            judge(&head(&lines), 4000, TOKEN)
        };
        assert_eq!(ask(&format!("/?token={TOKEN}"), &[]), Verdict::Welcome("/".into()));
        assert_eq!(ask(&format!("/web/viewer.html?file=%2Fr.pdf&token={TOKEN}"), &[]), Verdict::Welcome("/web/viewer.html?file=%2Fr.pdf".into()));
        assert_eq!(ask("/?token=0123456789abcdef01234568", &[]), Verdict::Refuse(403));
        assert_eq!(ask("/?token=", &[&format!("Cookie: corral-preview-4000={TOKEN}")]), Verdict::Refuse(403));
        assert_eq!(ask("/", &[]), Verdict::Refuse(403));
        assert_eq!(ask("/quarto-render/", &[]), Verdict::Refuse(403));
        assert_eq!(ask("/", &["Cookie: corral-preview-4000=0123456789abcdef01234568"]), Verdict::Refuse(403));
        assert_eq!(ask("/", &[&format!("Cookie: corral-preview-4001={TOKEN}")]), Verdict::Refuse(403));
        assert!(matches!(ask("/", &[&format!("Cookie: a=1; corral-preview-4000={TOKEN}; b=2")]), Verdict::Pass { .. }));
        assert!(matches!(ask("/", &["Cookie: a=1", &format!("Cookie: corral-preview-4000={TOKEN}")]), Verdict::Pass { .. }));
    }

    /// What Quarto gets: the request as it came, without the door's cookie, on a
    /// connection of its own; a WebSocket keeps its upgrade, and stays open.
    #[test]
    fn quarto_gets_one_request_a_connection_without_the_token() {
        let Verdict::Pass { head: out, upgrade, length } = judge(&head(&[
            "GET /report_files/libs/quarto.js HTTP/1.1", "Host: 127.0.0.1:4000", "Connection: keep-alive", "Keep-Alive: timeout=5",
            &format!("Cookie: theme=dark; corral-preview-4000={TOKEN}"), "Accept: */*",
        ]), 4000, TOKEN) else { panic!("refused") };
        assert_eq!(out, "GET /report_files/libs/quarto.js HTTP/1.1\r\nHost: 127.0.0.1:4000\r\nAccept: */*\r\nCookie: theme=dark\r\nConnection: close\r\n\r\n");
        assert!(!upgrade && length == 0);
        assert!(!out.contains(TOKEN));

        let Verdict::Pass { head: out, upgrade, .. } = judge(&head(&[
            "GET / HTTP/1.1", "Host: localhost:4000", "Upgrade: websocket", "Connection: keep-alive, Upgrade",
            "Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==", "Origin: http://localhost:4000", &format!("Cookie: corral-preview-4000={TOKEN}"),
        ]), 4000, TOKEN) else { panic!("refused") };
        assert!(upgrade);
        assert!(out.contains("Connection: keep-alive, Upgrade\r\n") && out.contains("Upgrade: websocket\r\n") && !out.contains("Cookie"), "{out}");

        let post = judge(&head(&["POST /x HTTP/1.1", "Host: 127.0.0.1:4000", "Content-Length: 12", &format!("Cookie: corral-preview-4000={TOKEN}")]), 4000, TOKEN);
        assert!(matches!(post, Verdict::Pass { length: 12, upgrade: false, .. }), "{post:?}");
        for bad in ["Transfer-Encoding: chunked", "Content-Length: -1", "Content-Length: x"] {
            let v = judge(&head(&["POST /x HTTP/1.1", "Host: 127.0.0.1:4000", bad, &format!("Cookie: corral-preview-4000={TOKEN}")]), 4000, TOKEN);
            assert_eq!(v, Verdict::Refuse(400), "{bad}");
        }
        for line in ["GET http://evil.example/ HTTP/1.1", "GET / HTTP/2", "GET /", "GET / HTTP/1.1 x", ""] {
            assert_eq!(judge(&head(&[line, "Host: 127.0.0.1:4000", &format!("Cookie: corral-preview-4000={TOKEN}")]), 4000, TOKEN), Verdict::Refuse(400), "{line}");
        }
    }

    /// The address Corral opens: Quarto's first page, with the token.
    #[test]
    fn the_address_carries_quartos_page_and_the_token() {
        let door = Door { port: 4000, token: TOKEN.into(), socket: PathBuf::new(), open: AtomicUsize::new(0) };
        assert_eq!(door.address("/"), format!("http://127.0.0.1:4000/?token={TOKEN}"));
        assert_eq!(door.address(""), format!("http://127.0.0.1:4000/?token={TOKEN}"));
        assert_eq!(door.address("web/viewer.html?file=r.pdf"), format!("http://127.0.0.1:4000/web/viewer.html?file=r.pdf&token={TOKEN}"));
    }

    /// A head sent a byte at a time gets the same time as a whole one: the time limit is
    /// for all of it, not for each read.
    #[test]
    fn a_slow_head_is_cut_off_at_its_time() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let slow = std::thread::spawn(move || {
            let mut c = TcpStream::connect(("127.0.0.1", port)).unwrap();
            for _ in 0..30 {
                if c.write_all(b"G").is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        let (mut stream, _) = listener.accept().unwrap();
        let started = Instant::now();
        assert!(read_head(&mut stream, Duration::from_millis(300)).is_none());
        let took = started.elapsed();
        assert!(took >= Duration::from_millis(300) && took < Duration::from_millis(900), "{took:?}");
        drop(stream);
        slow.join().unwrap();
    }

    /// Connections that never finish asking fill the door up to MOST; the next one is
    /// closed at once, and the door goes on once they go.
    #[test]
    fn the_door_answers_so_many_connections_at_once() {
        let dir = std::env::temp_dir().join(format!("corral-door-{}", env::random_hex(4)));
        std::fs::create_dir_all(&dir).unwrap();
        let door = Door::open(&dir.join("q.sock")).unwrap();
        let held: Vec<TcpStream> = (0..MOST).map(|_| TcpStream::connect(("127.0.0.1", door.port)).unwrap()).collect();
        let mut one_more = TcpStream::connect(("127.0.0.1", door.port)).unwrap();
        one_more.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut byte = [0u8; 1];
        assert_eq!(one_more.read(&mut byte).unwrap(), 0, "the connection past the limit was kept");
        drop(held);
        let mut answered = String::new();
        for _ in 0..50 {
            let mut c = TcpStream::connect(("127.0.0.1", door.port)).unwrap();
            c.write_all(format!("GET / HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n\r\n", door.port).as_bytes()).unwrap();
            answered.clear();
            let _ = c.read_to_string(&mut answered);
            if answered.starts_with("HTTP/1.1 403") {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(answered.starts_with("HTTP/1.1 403"), "{answered:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The whole way, against a stand-in for Quarto on a Unix socket: without the token
    /// nothing reaches it; the token gives the cookie, and the cookie the page, and
    /// Quarto never sees either.
    #[test]
    fn a_browser_with_the_token_reaches_quarto_and_nothing_else_does() {
        let dir = std::env::temp_dir().join(format!("corral-door-{}", env::random_hex(4)));
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("q.sock");
        let quarto = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let seen = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let heard = seen.clone();
        std::thread::spawn(move || {
            for mut s in quarto.incoming().flatten() {
                let mut buf = vec![0u8; 8192];
                let n = s.read(&mut buf).unwrap_or(0);
                heard.lock().unwrap().push(String::from_utf8_lossy(&buf[..n]).into_owned());
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\nConnection: close\r\n\r\nreport");
            }
        });
        let door = Door::open(&socket).unwrap();
        let ask = |request: String| {
            let mut s = TcpStream::connect(("127.0.0.1", door.port)).unwrap();
            s.write_all(request.as_bytes()).unwrap();
            let mut out = String::new();
            s.read_to_string(&mut out).unwrap();
            out
        };
        let host = format!("Host: 127.0.0.1:{}", door.port);
        assert!(ask(format!("GET /quarto-render/ HTTP/1.1\r\n{host}\r\n\r\n")).starts_with("HTTP/1.1 403"));
        assert!(ask(format!("GET / HTTP/1.1\r\nHost: evil.example:{}\r\nCookie: {}={}\r\n\r\n", door.port, cookie_name(door.port), door.token)).starts_with("HTTP/1.1 403"));
        assert!(seen.lock().unwrap().is_empty());

        let first = door.address("/").replace(&format!("http://127.0.0.1:{}", door.port), "");
        let welcome = ask(format!("GET {first} HTTP/1.1\r\n{host}\r\n\r\n"));
        let cookie = format!("{}={}", cookie_name(door.port), door.token);
        assert!(welcome.starts_with("HTTP/1.1 200") && welcome.contains(&format!("Set-Cookie: {cookie}; Path=/; HttpOnly; SameSite=Strict")), "{welcome}");
        assert!(welcome.contains("location.replace(\"/\")"), "{welcome}");
        assert!(seen.lock().unwrap().is_empty());

        let page = ask(format!("GET / HTTP/1.1\r\n{host}\r\nCookie: {cookie}\r\n\r\n"));
        assert!(page.starts_with("HTTP/1.1 200") && page.ends_with("report"), "{page}");
        let got = seen.lock().unwrap().clone();
        assert_eq!(got.len(), 1);
        assert!(!got[0].contains(&door.token) && got[0].contains("Connection: close"), "{}", got[0]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
