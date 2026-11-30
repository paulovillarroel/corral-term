//! The local audit log: every request an agent makes with `corral eval` (what it
//! ran, in which console, whether you approved it, what came back), one JSON line
//! each in ~/.local/state/corral/audit.jsonl. Nothing leaves your machine.
//! `corral audit` shows the latest ones; `--json` prints the lines as they are;
//! `--summary` sums up a session: what ran without asking, what you approved, allowed
//! for the rest of the session or refused, and why each one asked.
//! Entries older than `corral config audit_days` (90 by default) go away.

use crate::env;
use crate::i18n::tr;
use crate::json::{self, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;

pub fn file() -> PathBuf {
    env::state_dir().join("audit.jsonl")
}

/// Days the log keeps when `corral config audit_days` doesn't say.
pub const KEEP_DAYS: i64 = 90;

/// How many days the log keeps (`corral config audit_days`): 90 unless you set
/// another number; None for "forever", which keeps everything.
pub fn keep_days() -> Option<i64> {
    let v = env::config().get("audit_days").clone();
    if v.str() == Some("forever") {
        return None;
    }
    let n = v.str().and_then(|s| s.trim().parse::<i64>().ok()).or_else(|| v.num().map(|n| n as i64));
    Some(n.filter(|d| *d >= 1).unwrap_or(KEEP_DAYS))
}

/// Days since 1970-01-01 of a date in the Gregorian calendar.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = (if y >= 0 { y } else { y - 399 }) / 400;
    let yoe = y - era * 400;
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    era * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719468
}

/// The day of an entry, from its "time" ("YYYY-MM-DD hh:mm:ss", local).
fn entry_day(line: &str) -> Option<i64> {
    let entry = json::parse(line).ok()?;
    let date = entry.get("time").str()?.get(..10)?.to_string();
    let mut parts = date.split('-').map(|p| p.parse::<i64>().ok());
    let (y, m, d) = (parts.next()??, parts.next()??, parts.next()??);
    Some(days_from_civil(y, m, d))
}

/// Delete the entries older than the days the log keeps. Only the first line is
/// read when there is nothing to delete, which is almost always.
pub fn prune() {
    let Some(keep) = keep_days() else { return };
    let path = file();
    let Ok(f) = std::fs::File::open(&path) else { return };
    let mut first = String::new();
    if BufReader::new(f).read_line(&mut first).is_err() {
        return;
    }
    let (y, mo, d, ..) = env::local_now();
    let cutoff = days_from_civil(y as i64, mo as i64, d as i64) - keep;
    if entry_day(&first).is_none_or(|day| day >= cutoff) {
        return;
    }
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let kept: String = text.lines().filter(|l| entry_day(l).is_none_or(|day| day >= cutoff)).map(|l| format!("{l}\n")).collect();
    let _ = env::write_private(&path, kept.as_bytes());
}

/// One line in the log. `time` is added here; failures to write never stop the request.
pub fn record(mut entry: Value) {
    prune();
    let (y, mo, d, h, mi, s) = env::local_now();
    entry.set("time", format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02}").into());
    let path = file();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(mut f) = env::append_private(&path) {
        let _ = writeln!(f, "{}", entry.to_json());
    }
}

fn usage() -> &'static str {
    tr("usage: corral audit [--last N] [--json] | corral audit --summary [--today]",
       "uso: corral audit [--last N] [--json] | corral audit --summary [--today]")
}

/// `corral audit [--last N] [--json]`, `corral audit --summary [--today]`; `corral _audit
/// --summary` is the palette's popup.
pub fn run(args: &[String], popup: bool) -> Result<(), String> {
    let (mut last, mut raw, mut sum, mut today) = (20usize, false, false, false);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--last" => last = it.next().and_then(|n| n.parse().ok()).ok_or(usage())?,
            "--json" => raw = true,
            "--summary" => sum = true,
            "--today" => today = true,
            "-h" | "--help" => {
                println!("{}", usage());
                return Ok(());
            }
            other => return Err(trf!("unknown option {other}\n{}", "opción desconocida {other}\n{}", usage())),
        }
    }
    if sum {
        // From the palette there is no terminal to print to: a popup has one.
        if !popup && std::env::var_os("HERDR_PLUGIN_ID").is_some() {
            return crate::vars::open_popup("audit", &[]);
        }
        print!("{}", summary(today));
        if popup {
            println!("\n{}", tr("Press Enter to close.", "Presiona Enter para cerrar."));
            let _ = std::io::stdin().read_line(&mut String::new());
        }
        return Ok(());
    }
    if today {
        return Err(usage().into());
    }
    let text = std::fs::read_to_string(file()).unwrap_or_default();
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    let shown = &lines[lines.len().saturating_sub(last)..];
    if raw {
        for l in shown {
            println!("{l}");
        }
        return Ok(());
    }
    if shown.is_empty() {
        println!("{}", tr("No agent requests yet.", "Todavía no hay peticiones de agentes."));
        return Ok(());
    }
    for l in shown {
        let e = json::parse(l).unwrap_or(Value::Null);
        let outcome = match (e.get("decision").str(), e.get("status").str()) {
            (Some("ran"), Some(st)) => st.to_string(),
            (Some(d), _) => d.to_string(),
            _ => "?".into(),
        };
        let code = crate::term::visible(&e.get("code").str().unwrap_or("").replace('\n', " ⏎ "), false).0;
        let code: String = if code.chars().count() > 70 { code.chars().take(69).collect::<String>() + "…" } else { code };
        println!("{}  {:<12} {:<6} {:<8} {}", e.get("time").str().unwrap_or(""), outcome,
                 e.get("lang").str().unwrap_or(""), e.get("agent_pane").str().unwrap_or("-"), code);
    }
    println!("\n{}", trf!("{} in all · {}", "{} en total · {}", lines.len(), file().display()));
    Ok(())
}

/// The digest `corral audit --summary` prints: for the console in view's session, or,
/// with `today` or without a console that made requests, for today's.
fn summary(today: bool) -> String {
    let text = std::fs::read_to_string(file()).unwrap_or_default();
    let entries: Vec<Value> = text.lines().filter_map(|l| json::parse(l).ok()).collect();
    let session = if today { None } else { crate::profile::console_here() };
    let sid = session.as_ref().and_then(|s| s.get("id").str().map(String::from));
    // This console's own: its id, and when it started, since a new console can get an old id.
    let started = session.as_ref().and_then(|s| s.get("started").num());
    let mine: Vec<&Value> = entries.iter().filter(|e| {
        sid.is_some() && e.get("session").str() == sid.as_deref()
            && (started.is_none() || e.get("session_started").num().is_none_or(|t| Some(t) == started))
    }).collect();
    if let (Some(s), false) = (&session, mine.is_empty()) {
        let lang = if s.get("lang").str() == Some("python") || !s.get("python_version").is_null() { "Python" } else { "R" };
        let cwd = s.get("cwd").str().map(|c| crate::profile::short(std::path::Path::new(c))).unwrap_or_default();
        let title = trf!("What agents did in this {lang} session ({cwd})", "Lo que hicieron los agentes en esta sesión de {lang} ({cwd})");
        return digest(&title, &mine);
    }
    let (y, mo, d, ..) = env::local_now();
    let day = format!("{y:04}-{mo:02}-{d:02}");
    let todays: Vec<&Value> = entries.iter().filter(|e| e.get("time").str().is_some_and(|t| t.starts_with(&day))).collect();
    let mut title = trf!("What agents did today ({day}), in every console", "Lo que hicieron los agentes hoy ({day}), en todas las consolas");
    if !today && session.is_some() {
        title = trf!("This session has no agent requests yet. {title}", "Esta sesión todavía no tiene peticiones de agentes. {title}");
    }
    digest(&title, &todays)
}

/// Whether the user was asked about an entry: the popup showed it (newer entries say so),
/// they refused it or didn't answer, or, before entries said so, every request asked.
fn was_asked(e: &Value) -> bool {
    e.get("asked") == &Value::Bool(true)
        || matches!(e.get("decision").str(), Some("refused") | Some("not approved"))
        || (e.get("asked").is_null() && e.get("access").str() == Some("ask") && e.get("decision").str() == Some("ran"))
}

/// The digest of `entries`, oldest first, under `title`.
fn digest(title: &str, entries: &[&Value]) -> String {
    let mut out = format!("{title}\n");
    if entries.is_empty() {
        out += tr("\nNo agent requests.\n", "\nNo hay peticiones de agentes.\n");
        return out;
    }
    let time = |e: &Value| e.get("time").str().and_then(|t| t.get(11..16)).unwrap_or("").to_string();
    let decision = |e: &Value| e.get("decision").str().unwrap_or("").to_string();
    let ran = entries.iter().filter(|e| decision(e) == "ran").count();
    let asked: Vec<&&Value> = entries.iter().filter(|e| was_asked(e)).collect();
    let approved = asked.iter().filter(|e| decision(e) == "ran").count();
    let refused = entries.iter().filter(|e| decision(e) == "refused").count();
    let unanswered = entries.iter().filter(|e| decision(e) == "not approved").count();
    let errors = entries.iter().filter(|e| decision(e) == "ran" && e.get("status").str() == Some("error")).count();
    let other = entries.len() - ran - refused - unanswered;
    let mut counts = vec![trf!("{} ran without asking", "{} sin preguntar", ran - approved)];
    counts.push(trf!("{approved} approved by you", "{approved} aprobadas por ti"));
    if refused > 0 {
        counts.push(trf!("{refused} refused", "{refused} rechazadas"));
    }
    if unanswered > 0 {
        counts.push(trf!("{unanswered} unanswered", "{unanswered} sin respuesta"));
    }
    if other > 0 {
        counts.push(trf!("{other} didn't run (blocked, a busy console…)", "{other} no corrieron (bloqueadas, consola ocupada…)"));
    }
    let span = match (entries.first(), entries.last()) {
        (Some(a), Some(b)) if time(a) != time(b) => trf!(", {} to {}", ", de {} a {}", time(a), time(b)),
        (Some(a), _) => trf!(", at {}", ", a las {}", time(a)),
        _ => String::new(),
    };
    out += &trf!("\n{} requests{span}: {}", "\n{} peticiones{span}: {}", entries.len(), counts.join(", "));
    if errors > 0 {
        out += &trf!(" · {errors} ended in an error", " · {errors} terminaron con error");
    }
    out += "\n";
    // What you allowed for the rest of the session, and what ran because of it.
    let granted: Vec<(String, Vec<String>)> = entries.iter()
        .filter(|e| !e.get("granted").arr().is_empty())
        .map(|e| (time(e), e.get("granted").arr().iter().filter_map(|k| k.str().map(String::from)).collect()))
        .collect();
    // Only those that ran without asking: one that asked for another reason, or was
    // refused, didn't run because of the allowance.
    let by_allowance = entries.iter().filter(|e| !was_asked(e) && decision(e) == "ran" && !e.get("allowed").arr().is_empty()).count();
    if !granted.is_empty() {
        out += &format!("\n{}\n", tr("You allowed for the rest of the session", "Permitiste por el resto de la sesión"));
        for (t, kinds) in &granted {
            out += &format!("  {t}  {}\n", crate::profile::allows_words(kinds));
        }
        if by_allowance > 0 {
            out += &trf!("  {by_allowance} request(s) ran without asking because of it\n",
                         "  {by_allowance} petición(es) corrieron sin preguntar por eso\n");
        }
    } else if by_allowance > 0 {
        // Allowed before this period (yesterday, say), used in it.
        out += &trf!("\n{by_allowance} request(s) ran without asking because writing files was allowed for the session earlier\n",
                     "\n{by_allowance} petición(es) corrieron sin preguntar porque antes se autorizó escribir archivos en la sesión\n");
    }
    // Your decisions, the latest ones, each with why it asked and its code's first line.
    const SHOWN: usize = 12;
    if !asked.is_empty() {
        out += &format!("\n{}\n", tr("Your decisions", "Tus decisiones"));
        if asked.len() > SHOWN {
            out += &trf!("  … {} earlier ones: corral audit --last {}\n", "  … {} anteriores: corral audit --last {}\n",
                         asked.len() - SHOWN, entries.len());
        }
        for e in asked.iter().skip(asked.len().saturating_sub(SHOWN)) {
            let what = match decision(e).as_str() {
                "ran" if e.get("status").str() == Some("error") => tr("approved, error", "aprobada, con error"),
                "ran" => tr("approved", "aprobada"),
                "refused" => tr("refused", "rechazada"),
                _ => tr("no answer", "sin respuesta"),
            };
            let why: Vec<&str> = e.get("why").arr().iter().filter_map(|w| w.str()).collect();
            let why = if why.is_empty() { tr("every request asks", "cada petición pregunta").to_string() } else { why.join("; ") };
            // Written out, like the popup: an agent's code (or a reason quoting it) must not
            // move the cursor or hide lines when you read the log.
            let why = crate::term::visible(&why, false).0;
            out += &format!("  {}  {what:<12} {why}\n", time(e));
            let code = e.get("code").str().unwrap_or("");
            let mut first = crate::term::visible(code.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim(), false).0;
            if code.trim().lines().count() > 1 {
                first += " …";
            }
            let first: String = if first.chars().count() > 90 { first.chars().take(89).collect::<String>() + "…" } else { first };
            out += &format!("         {first}\n");
        }
    }
    out += &format!("\n{}\n", tr("Every request, with its code: corral audit (--json for every field).",
                                 "Cada petición, con su código: corral audit (--json para todos los campos)."));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_summary_counts_and_lists_your_decisions() {
        let lines = [
            r#"{"decision":"ran","access":"balanced","risk":[],"code":"summary(fit)","status":"ok","time":"2026-11-29 14:02:10"}"#,
            r#"{"decision":"ran","access":"balanced","risk":["writes or moves files: write.csv"],"asked":true,"why":["writes or moves files: write.csv"],"granted":["files"],"code":"write.csv(m, 'm.csv')","status":"ok","time":"2026-11-29 14:31:00"}"#,
            r#"{"decision":"ran","access":"balanced","risk":["writes or moves files: ggsave"],"allowed":["files"],"code":"ggsave('p.png')","status":"ok","time":"2026-11-29 14:35:00"}"#,
            r#"{"decision":"refused","access":"balanced","asked":true,"why":["deletes files: unlink"],"allowed":["files"],"code":"unlink('out',
 recursive = TRUE)","time":"2026-11-29 14:44:00"}"#,
            r#"{"decision":"ran","access":"ask","code":"x <- 1","status":"error","time":"2026-11-29 14:48:00"}"#,
        ];
        let entries: Vec<Value> = lines.iter().map(|l| json::parse(l).unwrap()).collect();
        let refs: Vec<&Value> = entries.iter().collect();
        let d = digest("Session", &refs);
        assert!(d.contains("5 requests, 14:02 to 14:48: 2 ran without asking, 2 approved by you, 1 refused"), "{d}");
        assert!(d.contains("1 ended in an error"), "{d}");
        // The refused request also had an allowed kind: it didn't run because of the allowance.
        assert!(d.contains("14:31  writing files") && d.contains("1 request(s) ran without asking because of it"), "{d}");
        assert!(d.contains("14:31  approved     writes or moves files: write.csv"), "{d}");
        assert!(d.contains("14:44  refused      deletes files: unlink") && d.contains("unlink('out', …"), "{d}");
        assert!(d.contains("14:48  approved, error every request asks"), "{d}");
        assert!(!d.contains("summary(fit)"), "requests that ran without asking aren't listed: {d}");
        assert!(digest("Empty", &[]).contains("No agent requests."));
        // An agent's control characters show written out, never reach the terminal.
        let sneaky = json::parse(r#"{"decision":"refused","asked":true,"why":["deletes files: unlink"],"code":"unlink('x') # \u001b[2J\u001b[1A","time":"2026-11-29 15:00:00"}"#).unwrap();
        let d = digest("Session", &[&sneaky]);
        assert!(!d.contains('\u{1b}') && d.contains('␛'), "{d:?}");
    }

    #[test]
    fn days_count_from_1970() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 3, 1), 11017);
        assert_eq!(days_from_civil(2024, 3, 1) - days_from_civil(2024, 2, 28), 2); // leap year
        assert_eq!(days_from_civil(2026, 11, 23) - days_from_civil(2026, 8, 25), 90);
    }

    #[test]
    fn entry_day_reads_the_time() {
        let line = r#"{"code":"1+1","time":"2026-11-23 10:15:00"}"#;
        assert_eq!(entry_day(line), Some(days_from_civil(2026, 11, 23)));
        assert_eq!(entry_day(r#"{"code":"x"}"#), None);
        assert_eq!(entry_day("not json"), None);
    }
}
