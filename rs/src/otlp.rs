//! The audit log's copy as OpenTelemetry log records (`corral config audit_forward otlp
//! [URL]`): each new line goes, as one record, to an OpenTelemetry collector, over OTLP's
//! HTTP transport in its JSON encoding, sent with curl. No SDK and no crate: a record is a
//! small JSON document, and curl is already there for installing.
//!
//! The address lives in Corral's settings, not in the OTEL_EXPORTER_OTLP_* variables:
//! Claude Code doesn't pass those to the commands its Bash tool runs, so `corral eval`
//! would see them only sometimes. It does pass TRACEPARENT when its tracing is on, and a
//! record made under it carries that trace, so it sits under the tool call that made it.

use crate::audit::Content;
use crate::json::{self, Value};
use crate::i18n::tr;

/// A collector on this machine, at OTLP's port for HTTP: what `otlp` alone sends to.
pub const DEFAULT_ENDPOINT: &str = "http://localhost:4318/v1/logs";

/// The scope Corral's records come from, and the name of each one's event.
const EVENT: &str = "corral.audit";

/// The address a value of audit_forward sends to, when it names OTLP: `otlp` alone is a
/// collector on this machine; `otlp URL` is the one at URL, with OTLP's path for logs
/// (/v1/logs) added to its path unless it already ends in it, before any query or
/// fragment. None when the value is something else (off, system, a command).
pub fn target(value: &str) -> Option<String> {
    let value = value.trim();
    let rest = match value.strip_prefix("otlp") {
        Some("") => return Some(DEFAULT_ENDPOINT.to_string()),
        Some(rest) if rest.starts_with(char::is_whitespace) => rest.trim(),
        _ => return None,
    };
    let (path, tail) = rest.split_at(rest.find(['?', '#']).unwrap_or(rest.len()));
    let path = path.trim_end_matches('/');
    Some(if path.ends_with("/v1/logs") { format!("{path}{tail}") } else { format!("{path}/v1/logs{tail}") })
}

/// The host in a URL, without its user, port or the brackets of an IPv6 address.
fn host(url: &str) -> &str {
    let rest = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority.rsplit_once('@').map(|(_, h)| h).unwrap_or(authority);
    match host_port.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or(""),
        None => host_port.split(':').next().unwrap_or(""),
    }
}

/// Whether a value that names OTLP can be used: one address, over http or https, with a
/// host. Checked when it is set, so a mistyped one is refused then, not found out in
/// corral doctor.
pub fn check(value: &str) -> Result<(), String> {
    let Some(url) = target(value) else { return Ok(()) };
    let web = url.starts_with("http://") || url.starts_with("https://");
    if url.chars().any(char::is_whitespace) || !web || host(&url).is_empty() {
        return Err(trf!("audit_forward otlp takes one address, http:// or https:// (the collector's, port 4318 by default): otlp {}",
                        "audit_forward otlp acepta una dirección, http:// o https:// (la del colector, puerto 4318 por defecto): otlp {}",
                        value.trim().strip_prefix("otlp").unwrap_or("").trim()));
    }
    Ok(())
}

/// Whether the collector at `url` is on this machine: localhost, 127.x.x.x or ::1. With
/// the sensitive profile Corral sends only there, since it keeps to the machine, and the
/// collector, a program of yours, sends on.
pub fn on_this_machine(url: &str) -> bool {
    let host = host(url).to_ascii_lowercase();
    host == "localhost" || host == "::1" || host.strip_prefix("127.").is_some_and(|r| {
        let parts: Vec<&str> = r.split('.').collect();
        parts.len() == 3 && parts.iter().all(|p| !p.is_empty() && p.len() <= 3 && p.bytes().all(|b| b.is_ascii_digit()) && p.parse::<u16>().is_ok_and(|n| n <= 255))
    })
}

/// The W3C trace context in TRACEPARENT (`00-<trace id>-<span id>-<flags>`), as a record
/// carries it: (trace id, span id, flags). None when it isn't there or isn't valid: ids in
/// lowercase hex, neither all zeros, version ff never valid, and version 00 exactly four
/// parts (a later version may add parts after them).
pub fn trace_context(traceparent: &str) -> Option<(String, String, u8)> {
    let parts: Vec<&str> = traceparent.trim().split('-').collect();
    let hex = |s: &str, n: usize| s.len() == n && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    let zeros = |s: &str| s.bytes().all(|b| b == b'0');
    let [version, trace, span, flags, ..] = parts[..] else { return None };
    if !hex(version, 2) || version == "ff" || (version == "00" && parts.len() != 4) {
        return None;
    }
    if !hex(trace, 32) || zeros(trace) || !hex(span, 16) || zeros(span) || !hex(flags, 2) {
        return None;
    }
    Some((trace.to_string(), span.to_string(), u8::from_str_radix(flags, 16).ok()?))
}

/// An attribute's value, in OTLP's JSON: strings, booleans, whole numbers (as strings,
/// since they are 64-bit), other numbers, and lists of strings. Anything else (an object,
/// a list of objects, null) stays only in the record's body.
fn any_value(v: &Value) -> Option<Value> {
    let one = |kind: &str, v: Value| Some(json::obj(vec![(kind, v)]));
    match v {
        Value::Str(s) => one("stringValue", s.as_str().into()),
        Value::Bool(b) => one("boolValue", (*b).into()),
        Value::Num(n) if n.is_finite() && n.fract() == 0.0 && n.abs() < 9.0e15 => one("intValue", format!("{}", *n as i64).into()),
        Value::Num(n) if n.is_finite() => one("doubleValue", (*n).into()),
        Value::Arr(items) if items.iter().all(|i| matches!(i, Value::Str(_))) => {
            let values = items.iter().filter_map(any_value).collect();
            one("arrayValue", json::obj(vec![("values", Value::Arr(values))]))
        }
        _ => None,
    }
}

fn attribute(key: &str, value: Value) -> Value {
    json::obj(vec![("key", key.into()), ("value", value)])
}

/// Each field of an audit line as an attribute, named corral.<field>, so a backend can
/// search and count by them: the decision, the language, the workspace, the session, what
/// was risky... Not its time (the record has its own) nor its code (in the body, whole).
fn attributes(entry: &Value) -> Vec<Value> {
    let Value::Obj(fields) = entry else { return Vec::new() };
    fields.iter().filter(|(k, _)| k != "time" && k != "code")
        .filter_map(|(k, v)| any_value(v).map(|v| attribute(&format!("corral.{k}"), v))).collect()
}

/// The line with each object of numbers as one field per number, named field.key
/// (checks_more.held), so a metadata copy's attributes hold all its body holds.
fn flat(entry: &Value) -> Value {
    let Value::Obj(fields) = entry else { return entry.clone() };
    let mut out = Vec::new();
    for (k, v) in fields {
        match v {
            Value::Obj(inner) if inner.iter().all(|(_, n)| matches!(n, Value::Num(_))) => {
                out.extend(inner.iter().map(|(k2, n)| (format!("{k}.{k2}"), n.clone())));
            }
            _ => out.push((k.clone(), v.clone())),
        }
    }
    Value::Obj(out)
}

/// How serious a line is, as OTLP numbers it: a request that was blocked, refused or not
/// approved is a warning (13); the rest, information (9).
fn severity(entry: &Value) -> (u8, &'static str) {
    match entry.get("decision").str() {
        Some("blocked" | "block" | "refused" | "not approved") => (13, "WARN"),
        _ => (9, "INFO"),
    }
}

fn os_type() -> &'static str {
    if cfg!(target_os = "macos") { "darwin" } else { "linux" }
}

/// One audit line as an OTLP request with one log record (ExportLogsServiceRequest, in its
/// JSON encoding). Its body is what a copy gets (`forwarded`: the line as the log has it,
/// or its time and SHA-256), so the SHA-256 of a whole line's body is the one `corral audit
/// --digests` lists. The line's fields go as attributes only when the copy gets it whole:
/// a fingerprint says nothing else, not even how serious the line was. `nanos` is when it
/// was written, in nanoseconds since 1970 (UTC); `traceparent`, the trace it was made in,
/// if any.
pub fn request(line: &str, content: Content, nanos: u128, traceparent: Option<&str>) -> String {
    let entry = json::parse(line).unwrap_or(Value::Null);
    let body = crate::audit::forwarded(line, content);
    let ((number, text), attrs) = match content {
        Content::Line => (severity(&entry), attributes(&entry)),
        // What the body keeps, and nothing else, goes as attributes too: an object of
        // counts (checks_more) as one attribute per count.
        Content::Metadata => (severity(&entry), attributes(&flat(&json::parse(&body).unwrap_or(Value::Null)))),
        Content::Digest => ((9, "INFO"), Vec::new()),
    };
    let mut record = json::obj(vec![
        ("timeUnixNano", nanos.to_string().into()),
        ("observedTimeUnixNano", nanos.to_string().into()),
        ("severityNumber", (number as f64).into()),
        ("severityText", text.into()),
        ("eventName", EVENT.into()),
        ("body", json::obj(vec![("stringValue", body.into())])),
        ("attributes", Value::Arr(attrs)),
    ]);
    if let Some((trace, span, flags)) = traceparent.and_then(trace_context) {
        record.set("traceId", trace.into());
        record.set("spanId", span.into());
        record.set("flags", (flags as f64).into());
    }
    let version = env!("CARGO_PKG_VERSION");
    let resource = json::obj(vec![("attributes", Value::Arr(vec![
        attribute("service.name", json::obj(vec![("stringValue", "corral".into())])),
        attribute("service.version", json::obj(vec![("stringValue", version.into())])),
        attribute("os.type", json::obj(vec![("stringValue", os_type().into())])),
    ]))]);
    let scope = json::obj(vec![("name", EVENT.into()), ("version", version.into())]);
    let scope_logs = json::obj(vec![("scope", scope), ("logRecords", Value::Arr(vec![record]))]);
    json::obj(vec![("resourceLogs", Value::Arr(vec![json::obj(vec![
        ("resource", resource), ("scopeLogs", Value::Arr(vec![scope_logs])),
    ])]))]).to_json()
}

/// The time now, in nanoseconds since 1970 (UTC).
pub fn now_nanos() -> u128 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0)
}

/// curl, set to POST the record on its standard input to `url`: no redirects, http or
/// https only, and its own time limit under the minute `corral _audit-forward` gives a
/// copy, so a collector that doesn't answer says so in curl's words. --fail makes an HTTP
/// error an exit status other than 0, with the status in its message; the status also
/// goes after the answer, on a line of its own, since only 200 means the collector got it
/// (`refused`). -q comes first so that ~/.curlrc can't change any of this (follow a
/// redirect, use a proxy), and a collector on this machine is reached directly, never
/// through a proxy, which could be elsewhere.
pub fn curl(url: &str) -> Result<std::process::Command, String> {
    // net: audit-copy (to the address you set, which may be on this machine)
    let curl = crate::env::which("curl").ok_or_else(|| crate::i18n::tr("curl isn't installed", "curl no está instalado").to_string())?;
    let mut cmd = std::process::Command::new(curl); // net: audit-copy
    cmd.arg("-q");
    if on_this_machine(url) {
        cmd.args(["--noproxy", "*"]);
    }
    cmd.args(["-sS", "--fail", "--proto", "=http,https", "--connect-timeout", "10", "--max-time", "50",
              "-H", "Content-Type: application/json", "--data-binary", "@-", "--write-out", "\n%{http_code}", "--", url]);
    Ok(cmd)
}

/// Why a collector that curl reached didn't take the record, from what curl printed: its
/// answer, then the HTTP status on a line of its own. None when it answered 200 and took
/// it all. A status other than 200 that curl didn't count as an error (a redirect it
/// didn't follow) didn't deliver it either, nor did a 200 whose answer isn't OTLP's, a
/// JSON object or nothing (a web page at the address, a login page say).
pub fn refused(out: &str) -> Option<String> {
    let (answer, status) = out.trim_end().rsplit_once('\n').unwrap_or(("", out.trim()));
    if status.trim() != "200" {
        return Some(trf!("it answered HTTP {}, where OTLP's answer for a record it took is 200",
                         "respondió HTTP {}, cuando la respuesta de OTLP a un registro recibido es 200", status.trim()));
    }
    if !answer.trim().is_empty() && !matches!(json::parse(answer.trim()), Ok(Value::Obj(_))) {
        return Some(tr("it answered 200, but not as an OTLP collector does (its answer isn't a JSON object): is that address a collector's?",
                       "respondió 200, pero no como un colector OTLP (su respuesta no es un objeto JSON): ¿esa dirección es la de un colector?").to_string());
    }
    rejected(answer)
}

/// What a collector that answered 200 still refused, from its answer's partialSuccess:
/// its message, or that it rejected the record. None when it took it all (an empty
/// answer, `{}`, or `{"partialSuccess":{}}`).
pub fn rejected(answer: &str) -> Option<String> {
    let partial = json::parse(answer.trim()).ok()?.get("partialSuccess").clone();
    let count = partial.get("rejectedLogRecords");
    let n = count.num().or_else(|| count.str().and_then(|s| s.trim().parse().ok())).unwrap_or(0.0);
    if n <= 0.0 {
        return None;
    }
    let said = partial.get("errorMessage").str().map(str::trim).unwrap_or("");
    Some(if said.is_empty() { crate::i18n::tr("the collector rejected the record", "el colector rechazó el registro").to_string() } else { said.to_string() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn otlp_alone_is_a_collector_here_and_a_url_gets_the_logs_path() {
        assert_eq!(target("otlp").as_deref(), Some(DEFAULT_ENDPOINT));
        assert_eq!(target("  otlp  ").as_deref(), Some(DEFAULT_ENDPOINT));
        assert_eq!(target("otlp http://collector:4318").as_deref(), Some("http://collector:4318/v1/logs"));
        assert_eq!(target("otlp http://collector:4318/").as_deref(), Some("http://collector:4318/v1/logs"));
        assert_eq!(target("otlp https://otlp.example.org/otlp").as_deref(), Some("https://otlp.example.org/otlp/v1/logs"));
        assert_eq!(target("otlp  https://h/v1/logs ").as_deref(), Some("https://h/v1/logs"));
        // Anything else is a command, or off, or the system log.
        for other in ["off", "system", "otlp-forward.sh", "otlpcat", "cat >> /srv/otlp", ""] {
            assert_eq!(target(other), None, "{other}");
        }
    }

    #[test]
    fn the_logs_path_goes_before_a_query_or_a_fragment() {
        assert_eq!(target("otlp https://c.example.org/v1/logs?tenant=a").as_deref(), Some("https://c.example.org/v1/logs?tenant=a"));
        assert_eq!(target("otlp https://c.example.org/?tenant=a").as_deref(), Some("https://c.example.org/v1/logs?tenant=a"));
        assert_eq!(target("otlp https://c.example.org/otlp#x").as_deref(), Some("https://c.example.org/otlp/v1/logs#x"));
    }

    #[test]
    fn curl_reads_no_curlrc_and_reaches_a_collector_here_without_a_proxy() {
        let args = |url: &str| curl(url).map(|c| c.get_args().map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>());
        let Ok(here) = args(DEFAULT_ENDPOINT) else { return }; // no curl on this machine
        assert_eq!(here[0], "-q", "-q only works as curl's first argument: {here:?}");
        assert!(here.windows(2).any(|w| w == ["--noproxy", "*"]), "{here:?}");
        let away = args("https://collector.example.org/v1/logs").unwrap();
        assert_eq!(away[0], "-q");
        assert!(!away.iter().any(|a| a == "--noproxy"), "a collector elsewhere may need your proxy: {away:?}");
    }

    #[test]
    fn only_an_answer_of_200_is_a_record_the_collector_took() {
        assert_eq!(refused("{}\n200"), None);
        assert_eq!(refused("\n200\n"), None);
        assert_eq!(refused(&(r#"{"partialSuccess":{}}"#.to_owned() + "\n200")), None);
        assert!(refused("\n302").is_some_and(|w| w.contains("HTTP 302")));
        assert!(refused("{}\n204").is_some_and(|w| w.contains("HTTP 204")));
        assert!(refused("").is_some());
        // A 200 that isn't OTLP's answer: a web page, a login page, a truncated body.
        for not_otlp in ["<html><body>Sign in</body></html>\n200", "[]\n200", "\"ok\"\n200", "{\"partial\n200"] {
            assert!(refused(not_otlp).is_some_and(|w| w.contains(crate::i18n::tr("JSON object", "objeto JSON"))), "{not_otlp}");
        }
        let partial = r#"{"partialSuccess":{"rejectedLogRecords":"1","errorMessage":"too large"}}"#.to_owned() + "\n200";
        assert_eq!(refused(&partial).as_deref(), Some("too large"));
    }

    #[test]
    fn a_collector_on_this_machine_is_told_by_its_host() {
        for here in [DEFAULT_ENDPOINT, "http://127.0.0.1:4318/v1/logs", "https://127.1.2.3/v1/logs", "http://[::1]:4318/v1/logs",
                     "http://LocalHost/v1/logs", "http://user@localhost:4318/v1/logs"] {
            assert!(on_this_machine(here), "{here}");
        }
        for away in ["https://collector.example.org:4318/v1/logs", "http://localhost.example.org/v1/logs", "http://127.0.0.1.example.org/v1/logs",
                     "http://10.0.0.5:4318/v1/logs", "http://evil.org/localhost/v1/logs", "http://localhost@evil.org/v1/logs", "http://127.0.0.256/v1/logs"] {
            assert!(!on_this_machine(away), "{away}");
        }
    }

    #[test]
    fn an_otlp_address_must_be_http_or_https_and_one_word() {
        assert!(check("otlp").is_ok());
        assert!(check("otlp https://collector.example.org:4318").is_ok());
        assert!(check("cat >> /srv/log").is_ok(), "a command isn't checked here");
        for good in ["otlp http://127.0.0.1:4318", "otlp http://[::1]:4318", "otlp http://user@localhost:4318"] {
            assert!(check(good).is_ok(), "{good}");
        }
        for bad in ["otlp collector:4318", "otlp file:///etc/passwd", "otlp http://", "otlp http://a b", "otlp ftp://h",
                    "otlp http://:4318", "otlp https://[]:4318", "otlp http://user@:4318", "otlp http://?x=1"] {
            assert!(check(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn traceparent_is_read_as_w3c_says() {
        let tp = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";
        assert_eq!(trace_context(tp), Some(("4bf92f3577b34da6a3ce929d0e0e4736".into(), "00f067aa0ba902b7".into(), 1)));
        assert_eq!(trace_context(&format!(" {tp}\n")).map(|t| t.2), Some(1));
        // A later version may add parts; version 00 may not.
        assert!(trace_context("01-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-00-extra").is_some());
        for bad in [
            "",
            "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01-extra",
            "ff-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01",
            "00-00000000000000000000000000000000-00f067aa0ba902b7-01",
            "00-4bf92f3577b34da6a3ce929d0e0e4736-0000000000000000-01",
            "00-4BF92F3577B34DA6A3CE929D0E0E4736-00f067aa0ba902b7-01",
            "00-4bf92f3577b34da6a3ce929d0e0e473-00f067aa0ba902b7-01",
            "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-1",
        ] {
            assert_eq!(trace_context(bad), None, "{bad}");
        }
    }

    const LINE: &str = r#"{"decision":"not approved","lang":"r","agent_pane":"w1:p2","workspace":"w1","access":"balanced","output":"full","code":"unlink('data.csv')","risk":["deletes files"],"asked":true,"printed_chars":12,"share":0.5,"changes":{"d":[1,2]},"time":"2026-12-12 10:00:00"}"#;

    fn record(r: &Value) -> &Value {
        &r.get("resourceLogs").arr()[0].get("scopeLogs").arr()[0].get("logRecords").arr()[0]
    }

    fn attrs(r: &Value) -> Vec<(String, String)> {
        record(r).get("attributes").arr().iter().map(|a| (a.get("key").str().unwrap_or("").to_string(), a.get("value").to_json())).collect()
    }

    #[test]
    fn a_whole_line_goes_as_the_body_with_its_fields_as_attributes() {
        let tp = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";
        let r = json::parse(&request(LINE, Content::Line, 1_797_000_000_123_456_789, Some(tp))).unwrap();
        let rec = record(&r);
        assert_eq!(rec.get("body").get("stringValue").str(), Some(LINE), "the body is the line as the log has it");
        assert_eq!(rec.get("timeUnixNano").str(), Some("1797000000123456789"), "nanoseconds as a string, not rounded");
        assert_eq!(rec.get("eventName").str(), Some("corral.audit"));
        assert_eq!((rec.get("severityNumber").num(), rec.get("severityText").str()), (Some(13.0), Some("WARN")), "not approved is a warning");
        assert_eq!((rec.get("traceId").str(), rec.get("spanId").str(), rec.get("flags").num()),
                   (Some("4bf92f3577b34da6a3ce929d0e0e4736"), Some("00f067aa0ba902b7"), Some(1.0)));
        let a = attrs(&r);
        let get = |k: &str| a.iter().find(|(key, _)| key == k).map(|(_, v)| v.as_str());
        assert_eq!(get("corral.decision"), Some(r#"{"stringValue":"not approved"}"#));
        assert_eq!(get("corral.asked"), Some(r#"{"boolValue":true}"#));
        assert_eq!(get("corral.printed_chars"), Some(r#"{"intValue":"12"}"#));
        assert_eq!(get("corral.share"), Some(r#"{"doubleValue":0.5}"#));
        assert_eq!(get("corral.risk"), Some(r#"{"arrayValue":{"values":[{"stringValue":"deletes files"}]}}"#));
        assert_eq!(get("corral.code"), None, "the code is in the body only");
        assert_eq!(get("corral.time"), None);
        assert_eq!(get("corral.changes"), None, "an object stays in the body");
        let res: Vec<String> = r.get("resourceLogs").arr()[0].get("resource").get("attributes").arr().iter()
            .map(|a| format!("{}={}", a.get("key").str().unwrap_or(""), a.get("value").get("stringValue").str().unwrap_or(""))).collect();
        assert!(res.contains(&"service.name=corral".to_string()), "{res:?}");
        assert!(res.contains(&format!("service.version={}", env!("CARGO_PKG_VERSION"))), "{res:?}");
    }

    #[test]
    fn a_fingerprint_goes_alone() {
        let r = json::parse(&request(LINE, Content::Digest, 1, None)).unwrap();
        let rec = record(&r);
        let body = rec.get("body").get("stringValue").str().unwrap_or("");
        assert_eq!(body, crate::audit::forwarded(LINE, Content::Digest), "the same fingerprint corral audit --digests lists");
        assert!(!r.to_json().contains("unlink") && !r.to_json().contains("not approved"), "no code and no decision: {}", r.to_json());
        assert!(rec.get("attributes").arr().is_empty());
        assert_eq!(rec.get("severityText").str(), Some("INFO"), "how serious it was says something about the line");
        assert!(rec.get("traceId").is_null(), "no TRACEPARENT, no trace");
    }

    /// Metadata: the body and the attributes hold the same fields, what the line says
    /// happened without its code, and the record keeps how serious it was and its trace.
    #[test]
    fn metadata_goes_without_the_code_and_keeps_what_happened() {
        let tp = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";
        let r = json::parse(&request(LINE, Content::Metadata, 1, Some(tp))).unwrap();
        let rec = record(&r);
        let body = rec.get("body").get("stringValue").str().unwrap_or("");
        assert_eq!(body, crate::audit::forwarded(LINE, Content::Metadata));
        assert!(!r.to_json().contains("unlink") && !r.to_json().contains("data.csv"), "{}", r.to_json());
        assert_eq!(rec.get("severityText").str(), Some("WARN"), "not approved, as with the whole line");
        assert_eq!(rec.get("traceId").str(), Some("4bf92f3577b34da6a3ce929d0e0e4736"));
        let keys: Vec<&str> = rec.get("attributes").arr().iter().filter_map(|a| a.get("key").str()).collect();
        assert_eq!(keys, ["corral.decision", "corral.lang", "corral.agent_pane", "corral.workspace", "corral.access", "corral.output",
                          "corral.risk", "corral.asked", "corral.printed_chars", "corral.sha256"], "{keys:?}");
        // Counts in an object go one attribute each.
        let r = json::parse(&request(r#"{"decision":"ran","checks_more":{"held":3,"failed":1}}"#, Content::Metadata, 1, None)).unwrap();
        let attrs: Vec<String> = record(&r).get("attributes").arr().iter()
            .map(|a| format!("{}={}", a.get("key").str().unwrap_or(""), a.get("value").to_json())).collect();
        assert!(attrs.contains(&r#"corral.checks_more.held={"intValue":"3"}"#.to_string()) && attrs.contains(&r#"corral.checks_more.failed={"intValue":"1"}"#.to_string()), "{attrs:?}");
    }

    #[test]
    fn a_record_carries_a_trace_only_when_traceparent_is_valid() {
        let r = json::parse(&request(LINE, Content::Line, 1, Some("garbage"))).unwrap();
        assert!(record(&r).get("traceId").is_null() && record(&r).get("spanId").is_null());
    }

    #[test]
    fn what_the_collector_still_refused_is_a_failure() {
        assert_eq!(rejected(""), None);
        assert_eq!(rejected("{}"), None);
        assert_eq!(rejected(r#"{"partialSuccess":{}}"#), None);
        assert_eq!(rejected(r#"{"partialSuccess":{"rejectedLogRecords":"0"}}"#), None);
        assert_eq!(rejected(r#"{"partialSuccess":{"rejectedLogRecords":"1","errorMessage":"too big"}}"#).as_deref(), Some("too big"));
        assert!(rejected(r#"{"partialSuccess":{"rejectedLogRecords":1}}"#).is_some());
    }
}
