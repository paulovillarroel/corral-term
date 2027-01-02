//! The local audit log: every request an agent makes with `corral eval` (what it
//! ran, in which console, whether you approved it, what came back), one JSON line
//! each in ~/.local/state/corral/audit.jsonl. Nothing leaves your machine.
//! `corral audit` shows the latest ones; `--json` prints the lines as they are;
//! `--summary` sums up a session: what ran without asking, what you approved, allowed
//! for the rest of the session or refused, and why each one asked. `--script` writes the
//! code agents ran in it, in order, as an R or Python script you can read, rerun or keep
//! (`--save` puts it in the session's folder). `--changes` lists what those requests
//! changed in the data: data frames, matrices and tables that lost or gained rows or
//! columns, appeared, went away or were replaced, as the console measured their shapes
//! before and after each one. `--noted` lists what requests that ran without asking did,
//! as the balanced profile noted it (files written, rows dropped, what the scripts they
//! ran did), with those shape changes: what to look at so that nothing is accepted unread.
//! Entries older than `corral config audit_days` (90 by default) go away.
//!
//! Each line names the one before it (`prev`, its SHA-256), so that a line changed,
//! removed or added after Corral wrote it shows: `corral audit --verify` follows them. The
//! cut of old lines notes the last one it removed (audit-cut.json), where the first line
//! left points; and Corral notes the last line it wrote (audit-last.json), which the next
//! line names, since lines removed from the end leave no line pointing at them.

use crate::env;
use crate::i18n::tr;
use crate::json::{self, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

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

/// The first day the log keeps, in days since 1970-01-01; None when it keeps everything.
/// What `corral verify` keeps follows it too (crate::verify::remove_old).
pub(crate) fn cutoff_day() -> Option<i64> {
    let keep = keep_days()?;
    let (y, mo, d, ..) = env::local_now();
    Some(days_from_civil(y as i64, mo as i64, d as i64) - keep)
}

/// Days since 1970-01-01 of a date in the Gregorian calendar.
pub(crate) fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = (if y >= 0 { y } else { y - 399 }) / 400;
    let yoe = y - era * 400;
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    era * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719468
}

/// The day of an entry, from its "time" ("YYYY-MM-DD hh:mm:ss", local).
fn entry_day(line: &str) -> Option<i64> {
    day_of(json::parse(line).ok()?.get("time").str()?)
}

/// Delete the entries older than the days the log keeps. Only the first line is
/// read when there is nothing to delete, which is almost always.
pub fn prune() {
    // Without the lock the cut waits for a later line: old lines kept a while longer
    // lose nothing, and a cut that ran alongside a line being written could.
    if let Some(_lock) = lock("audit.lock") {
        prune_held();
    }
}

/// prune(), for a caller that holds audit.lock: the cut reads the whole log and puts a
/// new one in its place, so a line another process added in between would be lost.
/// It removes the old lines at the start, and only those: one older after a newer one (a
/// clock set back) stays, so the lines left still follow one another. The last one it
/// removed goes in audit-cut.json, as the line the first one left was written after.
fn prune_held() {
    let Some(cutoff) = cutoff_day() else { return };
    let path = file();
    let Ok(f) = std::fs::File::open(&path) else { return };
    let mut first = String::new();
    if BufReader::new(f).read_line(&mut first).is_err() {
        return;
    }
    if entry_day(&first).is_none_or(|day| day >= cutoff) {
        return;
    }
    let Ok(bytes) = std::fs::read(&path) else { return };
    let (mut at, mut removed, mut last) = (0, 0u64, &bytes[..0]);
    for line in bytes.split_inclusive(|&b| b == b'\n') {
        let text = line.strip_suffix(b"\n").unwrap_or(line);
        if !entry_day(&String::from_utf8_lossy(text)).is_some_and(|day| day < cutoff) {
            break;
        }
        (at, removed, last) = (at + line.len(), removed + 1, text);
    }
    if removed > 0 && env::write_private(&path, &bytes[at..]).is_ok() {
        let (y, mo, d, h, mi, s) = env::local_now();
        let cut = json::obj(vec![
            ("sha256", crate::sha256::sha256_hex(last).into()),
            ("time", format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02}").into()),
            ("lines", (removed as f64).into()),
        ]);
        let _ = env::write_private(&cut_file(), cut.to_json().as_bytes());
    }
}

/// What the last cut of old lines removed: the SHA-256 of the last line it removed, which
/// the first line left names as the one before it, when, and how many lines.
pub fn cut_file() -> PathBuf {
    env::state_dir().join("audit-cut.json")
}

/// The last line Corral wrote to the log, its SHA-256 and time: lines removed from the end
/// leave no line pointing at them, and this shows they are gone.
pub fn last_file() -> PathBuf {
    env::state_dir().join("audit-last.json")
}

/// The line a log's first line was written after, as its `prev` names it: the last one the
/// cut removed (`cut`, audit-cut.json), or, with no cut, none: the SHA-256 of nothing.
fn start_link(cut: &Value) -> String {
    cut.get("sha256").str().map(String::from).unwrap_or_else(|| crate::sha256::sha256_hex(b""))
}

/// The link a new line gets (`prev`): the last line Corral wrote, as audit-last.json notes
/// it, so that lines removed from the end, or added after it, show at the next line too,
/// and stay shown. Without that note (lines from a Corral that didn't link them, or a note
/// that couldn't be written), the log's last line as the file has it, without its newline;
/// in an empty log, start_link's. Also whether the log ends where a line does: after one
/// cut short (a full disk), the new line starts a line of its own.
fn next_link(path: &Path) -> (String, bool) {
    let (last, whole) = last_line_sha(path).unwrap_or_else(|| (start_link(&env::read_json(&cut_file())), true));
    (noted_last(&env::read_json(&last_file())).unwrap_or(last), whole)
}

/// The SHA-256 a note of the last line written holds, when it is one.
fn noted_last(note: &Value) -> Option<String> {
    note.get("sha256").str().filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())).map(String::from)
}

/// The SHA-256 of a file's last line and whether a newline ends it; None for a file that
/// is empty, missing or can't be read. Read from the end in growing steps, so a long log
/// costs what a short one does.
fn last_line_sha(path: &Path) -> Option<(String, bool)> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    if len == 0 {
        return None;
    }
    let mut step = 16 << 10;
    loop {
        let from = len.saturating_sub(step);
        let mut bytes = Vec::new();
        f.seek(SeekFrom::Start(from)).and_then(|_| f.read_to_end(&mut bytes)).ok()?;
        let whole = bytes.last() == Some(&b'\n');
        let body = &bytes[..bytes.len() - usize::from(whole)];
        match body.iter().rposition(|&b| b == b'\n') {
            Some(at) => return Some((crate::sha256::sha256_hex(&body[at + 1..]), whole)),
            None if from == 0 => return Some((crate::sha256::sha256_hex(body), whole)),
            None => step *= 4,
        }
    }
}

/// The project a line is about, as each line keeps it in `project`: the folder's real
/// path, with your home folder as `~`, so that a copy of the line (audit_forward) doesn't
/// carry your user name. Callers give the folder the console started in, the one Corral's
/// profiles go by (crate::profile); record() falls back on the folder the command runs in.
pub(crate) fn project_of(dir: &Path) -> String {
    let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let (dir, home) = (real(dir), real(&env::home()));
    match dir.strip_prefix(&home) {
        Ok(rest) if home.parent().is_some() && rest.as_os_str().is_empty() => "~".into(),
        Ok(rest) if home.parent().is_some() => format!("~/{}", rest.display()),
        _ => dir.display().to_string(),
    }
}

/// One line in the log. `time` is added here, and `project` when the caller didn't say;
/// failures to write never stop the request, and `corral doctor` shows them (write_note).
/// The line goes in whole, in one write, under audit.lock with the cut of old lines:
/// consoles, agents and the end-of-turn hook write at once, and a line written in two
/// pieces could end up glued to another one. With `corral config audit_forward`, the line
/// also goes to that command, in the background (forward). Returns whether the line went in.
pub fn record(mut entry: Value) -> bool {
    if entry.get("project").is_null() {
        if let Ok(dir) = std::env::current_dir() {
            entry.set("project", project_of(&dir).into());
        }
    }
    let (y, mo, d, h, mi, s) = env::local_now();
    entry.set("time", format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02}").into());
    let path = file();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let line = {
        // Without the lock (audit.lock can't be opened), the line still goes in: one
        // write at the end of the file can't undo another's, and the line would otherwise
        // be lost for sure. Only the cut, which replaces the whole file, waits for it.
        let held = lock("audit.lock");
        if held.is_some() {
            prune_held();
        }
        let mut opened = env::append_private(&path);
        // Without audit.lock, the log itself is locked, through the file the line goes in,
        // until the note of the last line is written: two writers can't name the same line
        // as the one before theirs.
        // Should that fail too, the line still goes in, linked as if it were alone: a line
        // must never be lost, and one written at the same instant would show as a break in
        // --verify, not be hidden.
        if let (None, Ok(f)) = (&held, &opened) {
            use std::os::fd::AsRawFd;
            lock_fd(f.as_raw_fd());
        }
        // Linked to the line before it, so that one changed, removed or added in between shows.
        let (prev, whole) = next_link(&path);
        entry.set("prev", prev.into());
        let line = entry.to_json();
        let text = if whole { format!("{line}\n") } else { format!("\n{line}\n") };
        let wrote = match &mut opened {
            Ok(f) => f.write_all(text.as_bytes()),
            Err(e) => Err(std::io::Error::new(e.kind(), e.to_string())),
        };
        let ok = wrote.is_ok();
        write_note(wrote.err());
        if !ok {
            return false;
        }
        note_last(&line, entry.get("time").str().unwrap_or(""));
        drop(opened);
        line
    };
    forward(&line);
    true
}

/// Note the line just written as the last one (last_file): a whole copy first, moved into
/// place, so the note is the last one or this one, never half. One that can't be written
/// goes, so the next line links to the log's last line and not to an older one; --verify
/// then says the end isn't checked until a note is written again.
fn note_last(line: &str, time: &str) {
    let note = json::obj(vec![("sha256", crate::sha256::sha256_hex(line.as_bytes()).into()), ("time", time.into())]).to_json();
    if env::write_private(&last_file(), note.as_bytes()).is_err() {
        let _ = std::fs::remove_file(last_file());
    }
}

/// What `corral audit --verify` finds following the log's links.
pub struct Links {
    /// The log's lines.
    pub lines: usize,
    /// Those at its start from before Corral linked them, which nothing checks.
    pub unlinked: usize,
    /// When the first linked line was written.
    pub since: Option<String>,
    /// The cut of old lines the log starts after: when, and how many lines it removed.
    pub after_cut: Option<(String, u64)>,
    /// Each place a line doesn't follow the one before it, or the end isn't the last line
    /// Corral wrote, said in a line.
    pub breaks: Vec<String>,
}

/// Follow the links of the log on this machine, under audit.lock so that a line being
/// written isn't read half. Err when the log can't be read; no log is an empty one.
pub fn links() -> Result<Links, String> {
    let _held = lock("audit.lock");
    let bytes = match std::fs::read(file()) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(format!("{}: {e}", file().display())),
    };
    Ok(links_in(&bytes, &env::read_json(&cut_file()), &env::read_json(&last_file())))
}

/// links(), of a log's bytes, its cut's note and the note of the last line written.
fn links_in(bytes: &[u8], cut: &Value, last: &Value) -> Links {
    let mut lines: Vec<&[u8]> = bytes.split(|&b| b == b'\n').collect();
    if lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    let shas: Vec<String> = lines.iter().map(|l| crate::sha256::sha256_hex(l)).collect();
    let mut out = Links { lines: lines.len(), unlinked: 0, since: None, after_cut: None, breaks: Vec::new() };
    // The last whole line before each one: a line cut short (a write that failed) is said
    // once, and the next line names the one Corral wrote before it.
    let mut whole_before: Option<usize> = None;
    for (i, l) in lines.iter().enumerate() {
        let entry = std::str::from_utf8(l).ok().and_then(|t| json::parse(t).ok());
        let before = whole_before;
        if entry.is_some() {
            whole_before = Some(i);
        }
        let time = entry.as_ref().and_then(|e| e.get("time").str().map(String::from));
        let at = match &time {
            Some(t) => trf!("line {} ({t})", "línea {} ({t})", i + 1),
            None => trf!("line {}", "línea {}", i + 1),
        };
        let Some(prev) = entry.as_ref().and_then(|e| e.get("prev").str().map(String::from)) else {
            // Before the first linked line: from a Corral that didn't link them.
            if out.since.is_none() {
                out.unlinked += 1;
            } else if entry.is_some() {
                out.breaks.push(trf!("{at}: it names no line before it: Corral didn't write it there",
                                     "{at}: no nombra una línea anterior: Corral no la escribió ahí"));
            } else {
                out.breaks.push(trf!("{at}: it isn't a whole line Corral wrote: cut short, or changed",
                                     "{at}: no es una línea completa escrita por Corral: cortada, o cambiada"));
            }
            continue;
        };
        if out.since.is_none() {
            out.since = time.clone().or_else(|| Some(String::new()));
        }
        if let Some(b) = before {
            if prev != shas[b] {
                let n = b + 1;
                out.breaks.push(trf!("{at}: it was written after another line than line {n}: line {n} was changed, or lines between them were removed or added",
                                     "{at}: se escribió después de otra línea que la {n}: la línea {n} cambió, o se quitaron o agregaron líneas entre ambas"));
            }
        } else if prev == start_link(cut) {
            out.after_cut = cut.get("time").str().map(|t| (t.to_string(), cut.get("lines").num().unwrap_or(0.0) as u64));
        } else {
            out.breaks.push(match cut.get("time").str() {
                Some(t) => trf!("{at}: it was written after a line that isn't the last one the cut of old lines (audit_days) removed, at {t}: lines were removed from the start",
                                "{at}: se escribió después de una línea que no es la última que quitó el recorte de líneas viejas (audit_days), a las {t}: se quitaron líneas del comienzo"),
                None => trf!("{at}: it was written after a line that isn't there, and no cut of old lines (audit_days) removed it: lines were removed from the start",
                             "{at}: se escribió después de una línea que no está, y ningún recorte de líneas viejas (audit_days) la quitó: se quitaron líneas del comienzo"),
            });
        }
    }
    // The end: the last line Corral wrote, or, when every line was cut, the last one cut.
    // Linked lines with no note of it: the end can't be checked.
    if out.since.is_some() && noted_last(last).is_none() {
        out.breaks.push(tr("the end: Corral has no note of the last line it wrote (audit-last.json), so lines removed from the end wouldn't show: the note was removed, or couldn't be written",
                           "el final: Corral no tiene nota de la última línea que escribió (audit-last.json), así que no se verían líneas quitadas del final: la nota se borró, o no se pudo escribir").into());
    }
    if let Some(sha) = noted_last(last).as_deref() {
        let time = last.get("time").str().unwrap_or("?");
        let end = shas.last().cloned().unwrap_or_else(|| start_link(cut));
        if end != sha {
            out.breaks.push(match shas.iter().rposition(|s| s == sha) {
                Some(j) => trf!("the end: {} lines come after the last one Corral wrote, at {time}: something else added them",
                                "el final: {} líneas vienen después de la última que escribió Corral, a las {time}: otra cosa las agregó", lines.len() - 1 - j),
                None => trf!("the end: the last line Corral wrote, at {time}, isn't there: lines were removed from the end, or the log was put back from a copy",
                             "el final: la última línea que escribió Corral, a las {time}, no está: se quitaron líneas del final, o el registro se reemplazó por una copia"),
            });
        }
    }
    out
}

/// `corral audit --verify`: what links() found, and Err when a link breaks.
fn verify_command() -> Result<(), String> {
    let l = links()?;
    let linked = l.lines - l.unlinked;
    if l.lines == 0 && l.breaks.is_empty() {
        println!("{}", tr("No audit log yet.", "Todavía no hay registro de auditoría."));
        return Ok(());
    }
    if !l.breaks.is_empty() {
        let places = match l.breaks.len() {
            1 => tr("1 place", "1 lugar").to_string(),
            n => trf!("{n} places", "{n} lugares"),
        };
        println!("{}", trf!("✗ The audit log's links break in {places} ({} lines):", "✗ Los enlaces del registro de auditoría se cortan en {places} ({} líneas):", l.lines));
        for b in &l.breaks {
            println!("  {b}");
        }
        return Err(trf!("the audit log was changed after Corral wrote it", "el registro de auditoría cambió después de que Corral lo escribiera"));
    }
    if linked == 0 {
        println!("{}", trf!("The audit log's {} lines are from a Corral that didn't link them: the next line it writes starts the links.",
                            "Las {} líneas del registro de auditoría son de un Corral que no las enlazaba: la próxima línea que escriba empieza los enlaces.", l.lines));
        return Ok(());
    }
    let since = l.since.as_deref().filter(|s| !s.is_empty()).map(|s| trf!(" since {s}", " desde {s}")).unwrap_or_default();
    println!("{}", trf!("✓ The audit log's {linked} lines written{since} each follow the one they were written after: none was changed, removed or added in between, and the last is the last one Corral wrote.",
                        "✓ Las {linked} líneas del registro de auditoría escritas{since} siguen cada una a la que tenían al escribirse: ninguna cambió, se quitó o se agregó entre ellas, y la última es la última que escribió Corral."));
    if l.unlinked > 0 {
        println!("{}", trf!("  The {} lines before them are from a Corral that didn't link them: nothing checks those.",
                            "  Las {} líneas anteriores son de un Corral que no las enlazaba: nada las comprueba.", l.unlinked));
    }
    if let Some((t, n)) = &l.after_cut {
        println!("{}", trf!("  The first follows the last of the {n} lines the cut of old lines (audit_days) removed, at {t}.",
                            "  La primera sigue a la última de las {n} líneas que quitó el recorte de líneas viejas (audit_days), a las {t}."));
    }
    if forward_command(&env::config()).is_none() {
        println!("{}", tr("  Links show a line changed by hand or by mistake; a log rewritten whole, links and all, only a copy elsewhere shows: corral config audit_forward",
                          "  Los enlaces muestran una línea cambiada a mano o por error; un registro reescrito entero, enlaces incluidos, solo lo muestra una copia en otro lugar: corral config audit_forward"));
    }
    Ok(())
}

/// An exclusive lock on a file in Corral's state folder, held until the file it returns
/// closes; None when the lock file can't be opened, and then what it guards goes without
/// it, since a line must never stop a request.
pub(crate) fn lock(name: &str) -> Option<std::fs::File> {
    use std::os::fd::AsRawFd;
    let lock = std::fs::File::create(env::state_dir().join(name)).ok()?;
    lock_fd(lock.as_raw_fd()).then_some(lock)
}

/// An exclusive flock(2) on an open file, waiting for it, and waiting again when a signal
/// interrupts the wait; whether it was taken. Released when the file closes.
pub(crate) fn lock_fd(fd: i32) -> bool {
    loop {
        // SAFETY: flock on a descriptor the caller keeps open.
        if unsafe { crate::eval::flock(fd, crate::eval::LOCK_EX) } == 0 {
            return true;
        }
        if std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
            return false;
        }
    }
}

/// lock(), without waiting: None when another process holds it, or its file can't be opened.
fn try_lock(name: &str) -> Option<std::fs::File> {
    use std::os::fd::AsRawFd;
    const LOCK_NB: i32 = 4;
    let lock = std::fs::File::create(env::state_dir().join(name)).ok()?;
    // SAFETY: as in lock().
    (unsafe { crate::eval::flock(lock.as_raw_fd(), crate::eval::LOCK_EX | LOCK_NB) } == 0).then_some(lock)
}

/// Where record() notes lines it couldn't write, for `corral doctor`.
pub fn write_state_file() -> PathBuf {
    env::state_dir().join("audit-write.json")
}

/// Where the note goes when the state folder can't take it (a full disk, a read-only
/// folder): your own runtime folder, in memory on Linux (XDG_RUNTIME_DIR), or your own
/// temporary folder on macOS (TMPDIR). Both are yours alone; a shared /tmp isn't used.
fn write_state_fallback() -> Option<PathBuf> {
    let var = if cfg!(target_os = "macos") { "TMPDIR" } else { "XDG_RUNTIME_DIR" };
    let dir = PathBuf::from(std::env::var_os(var).filter(|v| !v.is_empty())?);
    dir.is_dir().then(|| dir.join("corral-audit-write.json"))
}

/// The note on lines that couldn't be written, from the state folder or, when it isn't
/// there, from the fallback.
fn read_write_note() -> Value {
    let note = env::read_json(&write_state_file());
    if !note.get("lost").is_null() {
        return note;
    }
    write_state_fallback().map(|p| env::read_json(&p)).unwrap_or(note)
}

/// The note written to the state folder, or to the fallback when that fails; once it is in
/// the state folder, the fallback's copy goes.
fn save_write_note(note: &Value) {
    let fallback = write_state_fallback();
    if env::write_private(&write_state_file(), note.to_json().as_bytes()).is_ok() {
        if let Some(f) = fallback.filter(|f| f.exists()) {
            let _ = std::fs::remove_file(f);
        }
    } else if let Some(f) = fallback {
        let _ = env::write_private(&f, note.to_json().as_bytes());
    }
}

/// A line that couldn't be written is counted, with when and why, in audit-write.json (or
/// its fallback, write_state_fallback); the first line written after that notes when
/// writing worked again, and the note goes away a week later. Called under audit.lock.
/// While nothing failed, the only cost is checking that the two files aren't there.
fn write_note(failed: Option<std::io::Error>) {
    let path = write_state_file();
    let fallback = write_state_fallback();
    let (y, mo, d, h, mi, s) = env::local_now();
    let now = format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02}");
    match failed {
        Some(e) => {
            let mut note = read_write_note();
            // A new run of failures: none noted yet (the file is missing, or holds no start),
            // or the last run ended.
            if note.get("since").str().is_none() || !note.get("ok_again").is_null() {
                note = json::obj(vec![("since", now.clone().into())]);
            }
            let lost = note.get("lost").num().unwrap_or(0.0) + 1.0;
            note.set("lost", lost.into());
            note.set("last", now.into());
            note.set("error", e.to_string().into());
            save_write_note(&note);
        }
        None if path.exists() || fallback.as_ref().is_some_and(|f| f.exists()) => {
            let mut note = read_write_note();
            match note.get("ok_again").str() {
                None => {
                    note.set("ok_again", now.into());
                    save_write_note(&note);
                }
                Some(t) if week_past(t, &now) => {
                    let _ = std::fs::remove_file(&path);
                    if let Some(f) = fallback {
                        let _ = std::fs::remove_file(f);
                    }
                }
                // Still only in the fallback: back to the state folder, as it is.
                Some(_) if fallback.as_ref().is_some_and(|f| f.exists()) => save_write_note(&note),
                Some(_) => {}
            }
        }
        None => {}
    }
}

/// Why `path`, not there yet, couldn't be created: the nearest folder above it that exists
/// must be a folder you can write in (access(2), which makes nothing). None when it can.
fn cant_create(path: &Path) -> Option<std::io::Error> {
    use std::os::unix::ffi::OsStrExt;
    extern "C" {
        fn access(path: *const std::ffi::c_char, mode: i32) -> i32;
    }
    const W_OK_X_OK: i32 = 2 | 1;
    let dir = path.ancestors().skip(1).find(|d| d.exists())?;
    if !dir.is_dir() {
        return Some(std::io::Error::other(trf!("{} isn't a folder", "{} no es una carpeta", dir.display())));
    }
    let c = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
    // SAFETY: a NUL-terminated path that lives through the call.
    (unsafe { access(c.as_ptr(), W_OK_X_OK) } != 0).then(std::io::Error::last_os_error)
}

/// Whether a week has gone by from `then` to `now` ("YYYY-MM-DD…" times).
fn week_past(then: &str, now: &str) -> bool {
    day_of(then).zip(day_of(now)).is_some_and(|(then, today)| today - then >= 7)
}

/// The day number of a "YYYY-MM-DD…" time, as entry_day counts them.
fn day_of(time: &str) -> Option<i64> {
    let date = time.get(..10)?;
    let mut parts = date.split('-').map(|p| p.parse::<i64>().ok());
    let (y, m, d) = (parts.next()??, parts.next()??, parts.next()??);
    Some(days_from_civil(y, m, d))
}

/// What `corral doctor` says about writing the log: Some((false, …)) while lines can't be
/// written, Some((true, …)) for a week after it worked again, with how many were lost and
/// when; None when every line went in. Its own check that the log opens for writing
/// catches a log that can't be written before a line is lost.
pub fn write_report() -> Option<(bool, String)> {
    let note = read_write_note();
    let path = file();
    let cant_open = if path.exists() {
        std::fs::OpenOptions::new().append(true).open(&path).err()
    } else {
        cant_create(&path)
    };
    let (y, mo, d, ..) = env::local_now();
    // A week after writing worked again, the note is done, even if no line came since to
    // remove it.
    let done = note.get("ok_again").str().is_some_and(|again| week_past(again, &format!("{y:04}-{mo:02}-{d:02}")));
    let lost = note.get("lost").num().map(|n| n as u64).filter(|_| !done);
    let (since, last, error) = (note.get("since").str().unwrap_or("?"), note.get("last").str().unwrap_or("?"), note.get("error").str().unwrap_or("?"));
    let lines = |n: u64| if n == 1 { tr("1 line couldn't be written", "1 línea no se pudo escribir").to_string() }
                         else { trf!("{n} lines couldn't be written", "{n} líneas no se pudieron escribir") };
    match (lost, note.get("ok_again").str(), cant_open) {
        (Some(lost), None, _) => Some((false, trf!("{} since {since}, the last at {last}: {error}", "{} desde {since}, la última a las {last}: {error}", lines(lost)))),
        (_, _, Some(e)) => Some((false, trf!("can't be written: {e}", "no se puede escribir: {e}"))),
        (Some(lost), Some(again), None) => Some((true, trf!("{} between {since} and {last} ({error}); written again since {again}",
                                                             "{} entre {since} y {last} ({error}); se escriben de nuevo desde {again}", lines(lost)))),
        (None, _, None) => None,
    }
}

/// The system log, for `corral config audit_forward system`: logger, which Linux and
/// macOS both have. util-linux's logger cuts a message at 1 KiB unless told more, and a
/// line holds the agent's code, often longer.
pub fn system_log_command() -> &'static str {
    if cfg!(target_os = "macos") { "logger -t corral" } else { "logger -t corral --size 65536" }
}

/// The command each new line goes to (`corral config audit_forward`), as `sh -c` runs
/// it, or `otlp [URL]` for an OpenTelemetry collector (crate::otlp); None when unset or off.
pub fn forward_command(cfg: &Value) -> Option<String> {
    match cfg.get("audit_forward").str().map(str::trim) {
        None | Some("" | "off") => None,
        Some("system") => Some(system_log_command().to_string()),
        Some(cmd) => Some(cmd.to_string()),
    }
}

/// Where copies go, as corral doctor says it: the command in quotes, or the OpenTelemetry
/// collector's address.
pub fn forward_shown(cmd: &str) -> String {
    match crate::otlp::target(cmd) {
        Some(url) => trf!("OpenTelemetry at {url}", "OpenTelemetry en {url}"),
        None => format!("\"{cmd}\""),
    }
}

/// Whether copies get only each line's fingerprint (`corral config audit_forward_content
/// digest`) rather than the whole line.
pub fn forward_digest(cfg: &Value) -> bool {
    cfg.get("audit_forward_content").str() == Some("digest")
}

/// What a copy gets for one line: the line as the log has it, or, as a digest, only its
/// time, the SHA-256 of the line (its bytes, without the newline) and the one before it
/// names (`prev`). A digest copy holds
/// none of the agents' code, and still shows a line changed or gone: `corral audit
/// --digests` lists the same for the log on this machine, to compare.
pub(crate) fn forwarded(line: &str, digest: bool) -> String {
    if !digest {
        return line.to_string();
    }
    let entry = json::parse(line).unwrap_or(Value::Null);
    let time = entry.get("time").str().unwrap_or("").to_string();
    let mut fields = vec![("time", time.into()), ("sha256", crate::sha256::sha256_hex(line.as_bytes()).into())];
    // The line before it, so that the copy's lines link as the log's do, and one missing
    // from the copy shows there too.
    if let Some(prev) = entry.get("prev").str() {
        fields.push(("prev", prev.into()));
    }
    json::obj(fields).to_json()
}

/// Hand a new line to the audit_forward command without waiting for it: `corral
/// _audit-forward` runs it, and notes in audit-forward.json whether it got there. The
/// command goes with the line, read from the same settings that made it a whole line or a
/// fingerprint, so a change meanwhile can't send one to a command set for the other.
/// To an OpenTelemetry collector, the line goes as a log record, made here: written now,
/// in the trace of the agent's tool call when it runs under one (TRACEPARENT).
///
/// With the sensitive profile, for all your work or for the project the line comes from,
/// Corral keeps to the machine: a collector elsewhere gets nothing, and corral doctor says
/// why. One on this machine still does; it sends on as you set it to.
fn forward(line: &str) {
    let cfg = env::config();
    let Some(cmd) = forward_command(&cfg) else { return };
    let digest = forward_digest(&cfg);
    if crate::otlp::target(&cmd).is_some_and(|url| !crate::otlp::on_this_machine(&url)) && keeps_to_the_machine(line) {
        note_forward(&cmd, Some(Failed::LocalOnly));
        return;
    }
    let (nanos, trace) = (crate::otlp::now_nanos(), std::env::var("TRACEPARENT").ok());
    let payload = copy_of(&cmd, line, digest, nanos, trace.as_deref());
    // What the copy is of, for audit-pending/ (waiting_note): which line, made how, for where.
    let time = json::parse(line).ok().and_then(|e| e.get("time").str().map(String::from)).unwrap_or_default();
    let note = json::obj(vec![
        ("sha256", crate::sha256::sha256_hex(line.as_bytes()).into()),
        ("time", time.into()),
        ("nanos", nanos.to_string().into()),
        ("traceparent", trace.map(Value::from).unwrap_or(Value::Null)),
        ("command", cmd.as_str().into()),
        ("digest", digest.into()),
    ]);
    let started = std::env::current_exe().and_then(|me| {
        let mut c = std::process::Command::new(me);
        c.arg("_audit-forward").arg(&cmd).arg(note.to_json());
        env::spawn_detached_with_input(&mut c, payload.as_bytes())
    });
    if let Err(e) = started {
        let failed = Failed::Start(e.to_string());
        settle(Some(waiting_note(note)), Some(&failed));
        note_forward(&cmd, Some(failed));
    }
}

/// What a copy to `cmd` gets for `line`: an OpenTelemetry request, or the line (or its
/// fingerprint) and a newline for a command.
fn copy_of(cmd: &str, line: &str, digest: bool, nanos: u128, traceparent: Option<&str>) -> String {
    match crate::otlp::target(cmd) {
        Some(_) => crate::otlp::request(line, digest, nanos, traceparent),
        None => format!("{}\n", forwarded(line, digest)),
    }
}

/// Whether the sensitive profile keeps this line's copy to the machine: for all your work,
/// for the folder this runs in, or for the session the line marks as sensitive.
fn keeps_to_the_machine(line: &str) -> bool {
    let marked = json::parse(line).ok().is_some_and(|e| matches!(e.get("sensitive"), Value::Bool(true)));
    marked || crate::profile::local_only(std::env::current_dir().ok().as_deref())
}

/// Where `corral _audit-forward` notes how the last copy went, for corral doctor.
pub fn forward_state_file() -> PathBuf {
    env::state_dir().join("audit-forward.json")
}

/// How long a copy may take before it counts as failed and is stopped.
const FORWARD_SECONDS: u64 = 60;

/// `corral _audit-forward`: run the audit_forward command with what comes on standard
/// input, from your home folder, for at most a minute. How it went goes in
/// audit-forward.json: the time of the last copy that got there, and of the last one that
/// didn't, with why (the command couldn't start, ended with another status than 0, or
/// gave no answer in time). For an OpenTelemetry collector, the command is curl, and a
/// record the collector answered for and still rejected didn't get there either.
pub fn forward_now(args: &[String]) -> Result<(), String> {
    use std::io::Read;
    let mut payload = Vec::new();
    std::io::stdin().read_to_end(&mut payload).map_err(|e| e.to_string())?;
    let Some(cmd) = args.first().map(|c| c.trim().to_string()).filter(|c| !c.is_empty()) else { return Ok(()) };
    // Noted before it is sent, so that a copy whose process ends without a word (the
    // machine shut down) still waits to be sent again.
    let waiting = args.get(1).and_then(|n| json::parse(n).ok()).map(waiting_note);
    let failure = send(&cmd, payload);
    settle(waiting, failure.as_ref());
    let got_there = failure.is_none();
    note_forward(&cmd, failure);
    // The destination answers again: the copies that didn't get there before go now.
    if got_there {
        resend_waiting(false);
    }
    Ok(())
}

/// Send one copy to `cmd`, for at most FORWARD_SECONDS: None when it got there.
fn send(cmd: &str, payload: Vec<u8>) -> Option<Failed> {
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    let otlp = crate::otlp::target(cmd);
    let mut command = match otlp.as_deref().map(crate::otlp::curl) {
        Some(Ok(curl)) => curl,
        Some(Err(e)) => return Some(Failed::Start(e)),
        None => {
            let mut sh = Command::new("sh");
            sh.arg("-c").arg(cmd);
            sh
        }
    };
    // In a process group of its own, so that stopping it stops what it started too.
    let answers = if otlp.is_some() { Stdio::piped() } else { Stdio::null() };
    let started = command.current_dir(env::home()).process_group(0)
        .stdin(Stdio::piped()).stdout(answers).stderr(Stdio::piped()).spawn();
    let mut child = match started {
        Ok(c) => c,
        Err(e) => return Some(Failed::Start(e.to_string())),
    };
    // Written from a thread: a command that doesn't read its input would otherwise block a
    // line longer than the pipe holds (64 KB) before the minute below starts counting.
    let (wtx, wrote) = std::sync::mpsc::channel();
    if let Some(mut stdin) = child.stdin.take() {
        std::thread::spawn(move || {
            let _ = wtx.send(stdin.write_all(&payload).is_ok());
        });
    }
    // Its messages, and a collector's answer, are read as they come, so a command that
    // says a lot never blocks on them, and only their first 64 KB are kept; and only
    // briefly once it ends, since something it left running can hold them open.
    let said = kept_first(child.stderr.take());
    let answer = kept_first(child.stdout.take());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(FORWARD_SECONDS);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if std::time::Instant::now() < deadline => std::thread::sleep(std::time::Duration::from_millis(20)),
            _ => {
                env::kill_group(child.id() as i32, 9);
                let _ = child.wait();
                break None;
            }
        }
    };
    let said = said.recv_timeout(std::time::Duration::from_secs(2)).unwrap_or_default();
    let first = said.lines().map(str::trim).find(|l| !l.is_empty()).map(|l| one_line(l)).unwrap_or_default();
    // Status 0 counts only when the command took the whole line: one that closed its input
    // early, or left it to something still running, didn't.
    let took_it = || wrote.recv_timeout(std::time::Duration::from_secs(2)).unwrap_or(false);
    match status {
        Some(s) if s.success() && took_it() => {
            // A collector can answer 200 and still reject the record (OTLP's partialSuccess).
            let answer = answer.recv_timeout(std::time::Duration::from_secs(2)).unwrap_or_default();
            otlp.and_then(|_| crate::otlp::refused(&answer)).map(|why| Failed::Rejected(one_line(&why)))
        }
        Some(s) if s.success() => Some(Failed::Input(first)),
        Some(s) => Some(match s.code() {
            Some(c) => Failed::Status(c, first),
            None => Failed::Signal,
        }),
        None => Some(Failed::Timeout),
    }
}

/// Where each copy waits until it gets there, one small file per line: which line (its
/// time and SHA-256: its content stays in the log only), how its copy was made (when, in
/// which trace, whole or as a fingerprint) and for where; whether it is being sent or
/// failed, and how many times it was tried.
fn waiting_dir() -> PathBuf {
    env::state_dir().join("audit-pending")
}

/// How long a copy may be "sending" before Corral takes it for one whose process ended
/// without saying: its minute, and some.
const SENDING_SECONDS: f64 = FORWARD_SECONDS as f64 + 30.0;
/// How many times a copy is sent again on its own, when a later one gets there; after
/// that, only `corral audit --resend` tries it.
const AUTO_TRIES: f64 = 3.0;

fn unix_seconds() -> f64 {
    (crate::otlp::now_nanos() / 1_000_000_000) as f64
}

/// A copy's note in audit-pending/, being sent from now, and the file it goes in, named
/// by when the copy was made, so that the folder's order is the log's.
fn waiting_note(mut note: Value) -> (PathBuf, Value) {
    let sha = note.get("sha256").str().unwrap_or("").to_string();
    let name = format!("{}-{}.json", note.get("nanos").str().unwrap_or("0"), sha.get(..16).unwrap_or(""));
    note.set("state", "sending".into());
    note.set("since", unix_seconds().into());
    let dir = waiting_dir();
    if std::fs::create_dir_all(&dir).is_ok() {
        env::make_private(&dir);
    }
    let path = dir.join(name);
    let _ = env::write_private(&path, note.to_json().as_bytes());
    (path, note)
}

/// After a copy was sent: its note goes when it got there, or when the sensitive profile
/// keeps it here; otherwise it says why not.
fn settle(waiting: Option<(PathBuf, Value)>, failure: Option<&Failed>) {
    let Some((path, mut note)) = waiting else { return };
    let Some(failure) = failure.filter(|f| !matches!(f, Failed::LocalOnly)) else {
        let _ = std::fs::remove_file(&path);
        return;
    };
    note.set("state", "failed".into());
    note.set("tries", (note.get("tries").num().unwrap_or(0.0) + 1.0).into());
    let (why, status, said) = failure.fields();
    note.set("why", why.into());
    note.set("status", status.map(|c| Value::from(c as f64)).unwrap_or(Value::Null));
    note.set("said", said.into());
    let _ = env::write_private(&path, note.to_json().as_bytes());
}

/// The copies waiting for `cmd`, as `digest` makes them, oldest first: those that failed,
/// and those whose sending went on too long. Notes for another destination or another
/// content, or older than the log keeps, are let go when `tidy`.
fn waiting_copies(cmd: &str, digest: bool, tidy: bool) -> Vec<(PathBuf, Value)> {
    let now = unix_seconds();
    let oldest = oldest_kept(now);
    let mut out: Vec<(PathBuf, Value)> = std::fs::read_dir(waiting_dir()).into_iter().flatten().flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .filter_map(|p| {
            let note = env::read_json(&p);
            let since = note.get("since").num().unwrap_or(0.0);
            if !for_the_copy(&note, cmd, digest, oldest) {
                if tidy {
                    let _ = std::fs::remove_file(&p);
                }
                return None;
            }
            let failed = note.get("state").str() == Some("failed") || now - since > SENDING_SECONDS;
            failed.then_some((p, note))
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// The oldest a line the log keeps can be, in unix seconds: None when audit_days keeps them
/// all.
fn oldest_kept(now: f64) -> Option<f64> {
    keep_days().map(|d| now - d as f64 * 86_400.0)
}

/// Whether a note is for the copy as it is set: the same destination and content, on a
/// line no older than the log keeps (its age, from when the copy was made).
fn for_the_copy(note: &Value, cmd: &str, digest: bool, oldest: Option<f64>) -> bool {
    let made = note.get("nanos").str().and_then(|n| n.parse::<u128>().ok()).map_or(0.0, |n| (n / 1_000_000_000) as f64);
    note.get("command").str() == Some(cmd) && note.get("digest") == &Value::Bool(digest) && oldest.is_none_or(|o| made >= o)
}

/// How many copies of lines wait for the destination in effect, for corral doctor.
pub fn copies_waiting(cfg: &Value) -> usize {
    forward_command(cfg).map_or(0, |cmd| waiting_copies(&cmd, forward_digest(cfg), false).len())
}

/// What a resend did: copies that got there, those that still wait (and why the first of
/// them didn't get there), those whose line is no longer in the log, those let go because
/// your settings changed meanwhile, and why nothing was sent, when the log couldn't be read
/// or the resend lock couldn't be taken.
#[derive(Default)]
struct Resent {
    sent: usize,
    left: usize,
    gone: usize,
    changed: usize,
    why: Option<String>,
    stopped: Option<String>,
}

/// Send again the copies that wait, oldest first, from their lines in the log, made as they
/// were; it stops at the first that doesn't get there, which waits again. One process at
/// a time: on its own, when a copy got there and another process is already at it, it
/// leaves it to that one; `manual` (corral audit --resend) waits its turn, and also tries
/// the copies already tried AUTO_TRIES times.
fn resend_waiting(manual: bool) -> Resent {
    let mut done = Resent::default();
    // No note was ever written: nothing waits, and nothing to keep two resends apart for.
    if !waiting_dir().is_dir() {
        return done;
    }
    let turn = if manual { lock("audit-resend.lock") } else { try_lock("audit-resend.lock") };
    if turn.is_none() {
        // Without it, two resends could send the same copies; an automatic one leaves them
        // to the resend that holds it.
        if manual {
            done.stopped = Some(tr("nothing was sent: the lock that keeps two resends apart (audit-resend.lock) can't be taken",
                                   "no se envió nada: no se puede tomar el candado que separa dos reenvíos (audit-resend.lock)").into());
        }
        return done;
    }
    let cfg = env::config();
    let Some(cmd) = forward_command(&cfg) else { return done };
    let digest = forward_digest(&cfg);
    let waiting: Vec<(PathBuf, Value)> = waiting_copies(&cmd, digest, true).into_iter()
        .filter(|(_, n)| manual || n.get("tries").num().unwrap_or(0.0) < AUTO_TRIES)
        .collect();
    if waiting.is_empty() {
        return done;
    }
    // A log that can't be read leaves every note as it is: only a line the log no longer
    // has is let go.
    let lines = match lines_by_sha(&waiting) {
        Ok(lines) => lines,
        Err(e) => {
            done.stopped = Some(trf!("the audit log can't be read, so nothing was sent and {} lines still wait: {e}",
                                     "no se puede leer el registro, así que no se envió nada y {} líneas siguen esperando: {e}", waiting.len()));
            return done;
        }
    };
    let mut queue = waiting.into_iter();
    for (path, note) in queue.by_ref() {
        // Your settings as they are now, before each copy: one changed meanwhile never sends
        // what you chose not to send, nor to where you no longer send.
        let cfg = env::config();
        let Some(cmd) = forward_command(&cfg) else {
            done.left = 1;
            done.why = Some(tr("the copy was turned off", "la copia se apagó").to_string());
            break;
        };
        if !for_the_copy(&note, &cmd, forward_digest(&cfg), oldest_kept(unix_seconds())) {
            let _ = std::fs::remove_file(&path);
            done.changed += 1;
            continue;
        }
        let digest = forward_digest(&cfg);
        let Some(line) = note.get("sha256").str().and_then(|sha| lines.get(sha)) else {
            let _ = std::fs::remove_file(&path);
            done.gone += 1;
            continue;
        };
        // The sensitive profile as it is now, for the project the line comes from.
        if crate::otlp::target(&cmd).is_some_and(|url| !crate::otlp::on_this_machine(&url)) && kept_here(line) {
            let _ = std::fs::remove_file(&path);
            note_forward(&cmd, Some(Failed::LocalOnly));
            continue;
        }
        let nanos = note.get("nanos").str().and_then(|n| n.parse::<u128>().ok()).unwrap_or_else(crate::otlp::now_nanos);
        let payload = copy_of(&cmd, line, digest, nanos, note.get("traceparent").str());
        let mut sending = note.clone();
        sending.set("state", "sending".into());
        sending.set("since", unix_seconds().into());
        let _ = env::write_private(&path, sending.to_json().as_bytes());
        let failure = send(&cmd, payload.into_bytes());
        settle(Some((path, note)), failure.as_ref());
        match failure {
            None => {
                done.sent += 1;
                note_forward(&cmd, None);
            }
            Some(f) => {
                done.left = 1;
                done.why = Some(failure_words(&f.as_state()));
                note_forward(&cmd, Some(f));
                break;
            }
        }
    }
    done.left += queue.count();
    done
}

/// The lines of the log whose SHA-256 a waiting copy names, by it: only lines with a
/// waiting copy's time are hashed. No log has none of them; one that can't be read is an
/// error.
fn lines_by_sha(waiting: &[(PathBuf, Value)]) -> Result<std::collections::HashMap<String, String>, String> {
    let shas: std::collections::HashSet<&str> = waiting.iter().filter_map(|(_, n)| n.get("sha256").str()).collect();
    let times: Vec<String> = waiting.iter().filter_map(|(_, n)| n.get("time").str()).map(|t| format!("\"time\":\"{t}\"")).collect();
    let text = match std::fs::read_to_string(file()) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e.to_string()),
    };
    Ok(text.lines()
        .filter(|l| times.iter().any(|t| l.contains(t.as_str())))
        .filter_map(|l| {
            let sha = crate::sha256::sha256_hex(l.as_bytes());
            shas.contains(sha.as_str()).then(|| (sha, l.to_string()))
        })
        .collect())
}

/// Whether the sensitive profile keeps a line here: marked so, or from a project it covers
/// now (the line's project, project_folder).
fn kept_here(line: &str) -> bool {
    let e = json::parse(line).unwrap_or(Value::Null);
    let project = e.get("project").str().map(|p| project_folder(p, &env::home()));
    matches!(e.get("sensitive"), Value::Bool(true)) || crate::profile::local_only(project.as_deref())
}

/// The folder a line's project names, as project_of writes it: `~` is your home folder and
/// `~/…` a folder under it; anything else, its own path.
fn project_folder(project: &str, home: &Path) -> PathBuf {
    match project.strip_prefix('~') {
        Some("") => home.to_path_buf(),
        Some(rest) if rest.starts_with('/') => home.join(&rest[1..]),
        _ => PathBuf::from(project),
    }
}

/// `corral audit --resend`: send the copies that wait now, and say how it went; an error
/// when some still wait.
fn resend_command() -> Result<(), String> {
    let cfg = env::config();
    let Some(cmd) = forward_command(&cfg) else {
        return Err(tr("no copy of the audit log is set: corral config audit_forward", "no hay una copia del registro configurada: corral config audit_forward").into());
    };
    let to = forward_shown(&cmd);
    let r = resend_waiting(true);
    if let Some(e) = r.stopped {
        return Err(e);
    }
    let mut not_sent = Vec::new();
    if r.gone > 0 {
        not_sent.push(trf!("{} no longer in the log", "{} ya no están en el registro", r.gone));
    }
    if r.changed > 0 {
        not_sent.push(trf!("{} let go, since your settings changed meanwhile", "{} descartadas, porque tus ajustes cambiaron entretanto", r.changed));
    }
    let gone = if not_sent.is_empty() { String::new() } else {
        trf!(" (not sent: {})", " (no enviadas: {})", not_sent.join("; "))
    };
    if r.sent + r.left == 0 {
        println!("{}{gone}", trf!("No line waits to be copied to {to}.", "Ninguna línea espera copiarse a {to}."));
        return Ok(());
    }
    let said = trf!("{} of {} lines got to {to}{gone}", "{} de {} líneas llegaron a {to}{gone}", r.sent, r.sent + r.left);
    match r.why {
        Some(why) => Err(trf!("{said}; {} still wait, the first because {why}", "{said}; {} siguen esperando, la primera porque {why}", r.left)),
        None => {
            println!("{said}.");
            Ok(())
        }
    }
}

/// The first 64 KB of what a command writes to one of its outputs, read from a thread
/// until it closes; empty when the output isn't there.
fn kept_first<R: std::io::Read + Send + 'static>(out: Option<R>) -> std::sync::mpsc::Receiver<String> {
    use std::io::Read;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut kept = Vec::new();
        if let Some(mut o) = out {
            let _ = o.by_ref().take(64 * 1024).read_to_end(&mut kept);
            // The rest is read and dropped, but for its last line: curl writes the HTTP
            // status there, after the answer (crate::otlp::refused).
            let (mut tail, mut buf) = (Vec::new(), [0u8; 8192]);
            while let Ok(n @ 1..) = o.read(&mut buf) {
                tail.extend_from_slice(&buf[..n]);
                let end = tail.iter().rposition(|b| !b.is_ascii_whitespace()).map_or(0, |i| i + 1);
                if let Some(nl) = tail[..end].iter().rposition(|b| *b == b'\n') {
                    tail.drain(..nl);
                }
                // A long last line with no end yet: only its end can matter.
                if tail.len() > 4096 {
                    tail.drain(..tail.len() - 64);
                }
            }
            kept.extend(tail);
        }
        let _ = tx.send(String::from_utf8_lossy(&kept).into_owned());
    });
    rx
}

/// Why a copy didn't get there, as audit-forward.json keeps it: in no language, so corral
/// doctor says it in yours.
#[derive(Clone)]
enum Failed {
    /// The command couldn't start (the system's message).
    Start(String),
    /// It ended with this status, and the first line it wrote to its standard error.
    Status(i32, String),
    /// It ended with status 0 without taking the whole line, and the first line it wrote
    /// to its standard error.
    Input(String),
    Signal,
    Timeout,
    /// An OpenTelemetry collector answered and still rejected the record: what it said.
    Rejected(String),
    /// The sensitive profile kept the record from a collector that isn't on this machine.
    LocalOnly,
}

impl Failed {
    /// As notes keep it: why (a word), the status it ended with, and what it said.
    fn fields(&self) -> (&'static str, Option<i32>, String) {
        match self.clone() {
            Failed::Start(e) => ("start", None, e),
            Failed::Status(c, first) => ("status", Some(c), first),
            Failed::Input(first) => ("input", None, first),
            Failed::Signal => ("signal", None, String::new()),
            Failed::Timeout => ("timeout", None, String::new()),
            Failed::Rejected(said) => ("rejected", None, said),
            Failed::LocalOnly => ("local-only", None, String::new()),
        }
    }

    /// The same, as audit-forward.json has it, for failure_words.
    fn as_state(&self) -> Value {
        let (why, status, said) = self.fields();
        json::obj(vec![("why", why.into()), ("status", status.map(|c| Value::from(c as f64)).unwrap_or(Value::Null)), ("said", said.into())])
    }
}

/// Note in audit-forward.json how a copy to `cmd` went: `failure` None when it got there.
fn note_forward(cmd: &str, failure: Option<Failed>) {
    let path = forward_state_file();
    // Copies of lines written close together run at once: each reads and writes the file
    // under a lock, so that one's success doesn't write over the other's failure.
    let _lock = forward_lock();
    // A copy to a command you have since replaced says nothing about the one in effect,
    // and noting it would start that one's notes over.
    if forward_command(&env::config()).as_deref() != Some(cmd) {
        return;
    }
    let mut state = env::read_json(&path);
    // What was noted for another command says nothing about this one.
    if state.get("command").str() != Some(cmd) {
        state = Value::obj();
        state.set("command", cmd.into());
    }
    let (y, mo, d, h, mi, s) = env::local_now();
    let now = format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02}");
    // Which came last, apart from the times: two copies can end in the same second.
    state.set("last", if failure.is_some() { "failed" } else { "ok" }.into());
    let Some(failure) = failure else {
        state.set("ok", now.into());
        let _ = env::write_private(&path, state.to_json().as_bytes());
        return;
    };
    state.set("failed", now.into());
    let (why, status, said) = failure.fields();
    state.set("why", why.into());
    match status {
        Some(c) => state.set("status", (c as f64).into()),
        None => state.remove("status"),
    }
    state.set("said", said.into());
    let _ = env::write_private(&path, state.to_json().as_bytes());
}

/// An exclusive lock on audit-forward.lock, held until the file it returns closes; None
/// when the lock file can't be opened, and then the note goes without it.
fn forward_lock() -> Option<std::fs::File> {
    lock("audit-forward.lock")
}

/// Why the last copy failed, in your language, from what audit-forward.json kept.
fn failure_words(state: &Value) -> String {
    let said = state.get("said").str().unwrap_or("").to_string();
    match (state.get("why").str(), state.get("status").num()) {
        (Some("start"), _) => trf!("it couldn't start: {said}", "no pudo empezar: {said}"),
        (Some("status"), Some(c)) if said.is_empty() => trf!("it ended with status {c}", "terminó con estado {c}"),
        (Some("status"), Some(c)) => trf!("it ended with status {c}: {said}", "terminó con estado {c}: {said}"),
        (Some("input"), _) if said.is_empty() => tr("it ended without taking the whole line", "terminó sin recibir la línea completa").to_string(),
        (Some("input"), _) => trf!("it ended without taking the whole line: {said}", "terminó sin recibir la línea completa: {said}"),
        (Some("signal"), _) => tr("a signal stopped it", "lo detuvo una señal").to_string(),
        (Some("rejected"), _) => trf!("the collector rejected it: {said}", "el colector la rechazó: {said}"),
        (Some("local-only"), _) => tr("the sensitive profile keeps Corral to this machine, and that collector isn't on it: send to one here (corral config audit_forward otlp), which sends on",
                                      "el perfil sensible mantiene a Corral en esta máquina, y ese colector no está en ella: envía a uno aquí (corral config audit_forward otlp), que reenvía").to_string(),
        (Some("timeout"), _) => trf!("no answer in {FORWARD_SECONDS} seconds, so Corral stopped it",
                                     "sin respuesta en {FORWARD_SECONDS} segundos, así que Corral lo detuvo"),
        _ => tr("Corral can't tell why", "Corral no sabe por qué").to_string(),
    }
}

/// How copies to `cmd` have gone, for corral doctor: (all well, what to say). Only what
/// was noted for this very command counts.
pub fn forward_report(state: &Value, cmd: &str) -> (bool, String) {
    let noted = |k: &str| state.get(k).str().filter(|_| state.get("command").str() == Some(cmd)).map(String::from);
    match (noted("ok"), noted("failed")) {
        (None, None) => (true, tr("no line copied yet", "todavía no se copia ninguna línea").to_string()),
        (Some(ok), None) => (true, trf!("the last one got there at {ok}", "la última llegó a las {ok}")),
        (ok, Some(failed)) => {
            let why = failure_words(state);
            let ok_last = match state.get("last").str() {
                Some(last) => last == "ok",
                None => ok.as_ref().is_some_and(|ok| ok > &failed),
            };
            match ok.filter(|_| ok_last) {
                Some(ok) => (true, trf!("the last one got there at {ok}; one failed before, at {failed}: {why}",
                                        "la última llegó a las {ok}; antes falló una, a las {failed}: {why}")),
                None => (false, trf!("the last one failed, at {failed}: {why}", "la última falló, a las {failed}: {why}")),
            }
        }
    }
}

fn usage() -> &'static str {
    tr("usage: corral audit [--last N] [--json] | corral audit --summary|--changes|--noted|--checks [--today]\n       corral audit --script [--save] [--today] [--lang r|python] | corral audit --digests | corral audit --resend | corral audit --verify",
       "uso: corral audit [--last N] [--json] | corral audit --summary|--changes|--noted|--checks [--today]\n     corral audit --script [--save] [--today] [--lang r|python] | corral audit --digests | corral audit --resend | corral audit --verify")
}

/// `corral audit [--last N] [--json]`, `corral audit --summary|--changes|--noted|--checks
/// [--today]`; `corral _audit --summary`, `--changes`, `--noted` and `--checks` are the
/// palette's popups. `corral audit --digests` lists each line's time and SHA-256, as a
/// digest copy gets them (audit_forward_content digest), to compare with that copy;
/// `corral audit --resend` sends again the copies that didn't get there; `corral audit
/// --verify` follows the lines' links (links()).
pub fn run(args: &[String], popup: bool) -> Result<(), String> {
    let (mut last, mut raw, mut sum, mut today) = (20usize, false, false, false);
    let (mut data, mut noted_only, mut checks_only) = (false, false, false);
    let (mut as_script, mut save, mut lang) = (false, false, None::<String>);
    let (mut digests, mut resend, mut verify) = (false, false, false);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--last" => last = it.next().and_then(|n| n.parse().ok()).ok_or(usage())?,
            "--json" => raw = true,
            "--summary" => sum = true,
            "--changes" => data = true,
            "--noted" => noted_only = true,
            "--checks" => checks_only = true,
            "--today" => today = true,
            "--script" => as_script = true,
            "--save" => save = true,
            "--digests" => digests = true,
            "--resend" => resend = true,
            "--verify" => verify = true,
            "--lang" => match it.next().map(String::as_str) {
                Some(l @ ("r" | "python")) => lang = Some(l.to_string()),
                _ => return Err(usage().into()),
            },
            "-h" | "--help" => {
                println!("{}", usage());
                return Ok(());
            }
            other => return Err(trf!("unknown option {other}\n{}", "opción desconocida {other}\n{}", usage())),
        }
    }
    if (save || lang.is_some()) && !as_script {
        return Err(usage().into());
    }
    if resend {
        if args.len() > 1 {
            return Err(usage().into());
        }
        return resend_command();
    }
    if verify {
        if args.len() > 1 {
            return Err(usage().into());
        }
        return verify_command();
    }
    if digests {
        if args.len() > 1 {
            return Err(usage().into());
        }
        // No log yet lists nothing; one that can't be read says so, since it isn't the same
        // as one that is empty when you compare it with a copy.
        let text = match std::fs::read_to_string(file()) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(format!("{}: {e}", file().display())),
        };
        for l in text.lines().filter(|l| !l.trim().is_empty()) {
            println!("{}", forwarded(l, true));
        }
        return Ok(());
    }
    if as_script {
        if sum || raw || data || noted_only || checks_only {
            return Err(usage().into());
        }
        return script_command(today, lang.as_deref(), save);
    }
    if sum || data || noted_only || checks_only {
        if [sum, data, noted_only, checks_only].iter().filter(|x| **x).count() > 1 || raw {
            return Err(usage().into());
        }
        // From the palette there is no terminal to print to: a popup has one.
        if !popup && std::env::var_os("HERDR_PLUGIN_ID").is_some() {
            let pane = if data { "audit-changes" } else if noted_only { "audit-noted" } else if checks_only { "audit-checks" } else { "audit" };
            return crate::vars::open_popup(pane, &[]);
        }
        print!("{}", if data { changes_text(today) } else if noted_only { noted_text(today) } else if checks_only { checks_text(today) } else { summary(today) });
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
            match json::parse(l) {
                Ok(e) if hide_values(&e) => println!("{}", for_agent(e).to_json()),
                _ => println!("{l}"),
            }
        }
        return Ok(());
    }
    if shown.is_empty() {
        println!("{}", tr("No agent requests yet.", "Todavía no hay peticiones de agentes."));
        return Ok(());
    }
    for e in shown_entries(&lines, shown) {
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

/// The entries of the lines `corral audit` shows, the end of a request with the request's
/// own. One whose own line comes before the ones shown is shown with that line's code.
fn shown_entries(lines: &[&str], shown: &[&str]) -> Vec<Value> {
    let mut entries = joined(shown.iter().map(|l| json::parse(l).unwrap_or(Value::Null)).collect());
    for e in entries.iter_mut().filter(|e| is_end(e)) {
        let rid = e.get("request").str().unwrap_or("").to_string();
        let own = lines[..lines.len() - shown.len()].iter().rev().filter(|l| l.contains(&rid))
            .filter_map(|l| json::parse(l).ok()).find(|o| ends(o, e));
        if let Some(mut own) = own {
            add_end(&mut own, e);
            *e = own;
        }
    }
    entries
}

/// Whether an entry is the end of a request that outlived the `corral eval` that waited for
/// it: a line of its own, after the request's (crate::witness).
pub(crate) fn is_end(e: &Value) -> bool {
    e.get("decision").str() == Some("ended")
}

/// The entries with each request in one: the end of one that outlived its `corral eval`
/// goes into the request's own entry, with how it ended in place of the timeout and what it
/// did (its files, the data's changes, its warnings), and when (`ended`). The end of a
/// request whose own line isn't here stays as it is.
pub(crate) fn joined(entries: Vec<Value>) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::with_capacity(entries.len());
    for e in entries {
        let own = if is_end(&e) { out.iter_mut().rev().find(|o| ends(o, &e)) } else { None };
        match own {
            Some(own) => add_end(own, &e),
            None => out.push(e),
        }
    }
    out
}

/// Whether an entry's line was written before its code ended: `corral eval` stopped waiting
/// for it (timeout), or it is a job, whose line goes in as it starts (running).
pub(crate) fn open(e: &Value) -> bool {
    matches!(e.get("status").str(), Some("timeout" | "running"))
}

/// Whether an entry is a job: code that ran in a process of its own (crate::jobs).
pub(crate) fn is_job(e: &Value) -> bool {
    e.get("job") == &Value::Bool(true)
}

/// Whether `end` is the end of `own`'s request, still without one.
pub(crate) fn ends(own: &Value, end: &Value) -> bool {
    is_end(end) && own.get("decision").str() == Some("ran") && open(own)
        && !end.get("request").is_null() && own.get("request") == end.get("request") && own.get("session") == end.get("session")
}

/// Put in a request's entry what the line of its end says.
pub(crate) fn add_end(own: &mut Value, end: &Value) {
    let Value::Obj(fields) = end else { return };
    for (k, v) in fields {
        match k.as_str() {
            "decision" | "prev" => {}
            "time" => own.set("ended", v.clone()),
            _ => own.set(k, v.clone()),
        }
    }
}

/// The entries a digest or a script covers: the console in view's session, when it has
/// made requests; else today's, in every console.
struct Chosen {
    /// The session they are from (None: today's).
    session: Option<Value>,
    /// The console in view, if any, whether or not it made requests.
    here: Option<Value>,
    entries: Vec<Value>,
    day: String,
}

fn chosen(today: bool) -> Chosen {
    let text = std::fs::read_to_string(file()).unwrap_or_default();
    let mut entries = joined(text.lines().filter_map(|l| json::parse(l).ok()).collect());
    // The end of a request whose own line the log no longer has.
    entries.retain(|e| !is_end(e));
    let here = if today { None } else { crate::profile::console_here() };
    let sid = here.as_ref().and_then(|s| s.get("id").str().map(String::from));
    // This console's own: its id, and when it started, since a new console can get an old id.
    let started = here.as_ref().and_then(|s| s.get("started").num());
    let mine: Vec<Value> = entries.iter().filter(|e| {
        sid.is_some() && e.get("session").str() == sid.as_deref()
            && (started.is_none() || e.get("session_started").num().is_none_or(|t| Some(t) == started))
    }).cloned().collect();
    let (y, mo, d, ..) = env::local_now();
    let day = format!("{y:04}-{mo:02}-{d:02}");
    if here.is_some() && !mine.is_empty() {
        return Chosen { session: here.clone(), here, entries: mine, day };
    }
    let todays = entries.into_iter().filter(|e| e.get("time").str().is_some_and(|t| t.starts_with(&day))).collect();
    Chosen { session: None, here, entries: todays, day }
}

/// A session's language, as its record says it.
fn session_lang(s: &Value) -> &'static str {
    if s.get("lang").str() == Some("python") || !s.get("python_version").is_null() { "python" } else { "r" }
}

/// The digest `corral audit --summary` prints: for the console in view's session, or,
/// with `today` or without a console that made requests, for today's.
fn summary(today: bool) -> String {
    let c = chosen(today);
    let entries: Vec<&Value> = c.entries.iter().collect();
    if let Some(s) = &c.session {
        let lang = if session_lang(s) == "python" { "Python" } else { "R" };
        let cwd = s.get("cwd").str().map(|c| crate::profile::short(std::path::Path::new(c))).unwrap_or_default();
        let title = trf!("What agents did in this {lang} session ({cwd})", "Lo que hicieron los agentes en esta sesión de {lang} ({cwd})");
        return digest(&title, &entries);
    }
    let day = &c.day;
    let mut title = trf!("What agents did today ({day}), in every console", "Lo que hicieron los agentes hoy ({day}), en todas las consolas");
    if !today && c.here.is_some() {
        title = trf!("This session has no agent requests yet. {title}", "Esta sesión todavía no tiene peticiones de agentes. {title}");
    }
    digest(&title, &entries)
}

/// Whether an entry's code ran in the console: "ran", except a request that expired before
/// the console reached it (recorded as ran, with status expired). One that ran and ended in
/// an error, or in a timeout, did run.
fn executed(e: &Value) -> bool {
    e.get("decision").str() == Some("ran") && e.get("status").str() != Some("expired")
}

/// Whether an entry's code belongs in the script: it ran, and it ran to its end (or to an
/// error). One the agent stopped waiting for (timeout), with no end in the log yet, may have
/// run in part, or not at all: the log can't say, so it is only counted. A job's didn't run
/// in the session, so it is a comment there (job_block).
fn in_script(e: &Value) -> bool {
    executed(e) && !open(e) && !is_job(e)
}

/// Text for one comment line: control characters written out, no line breaks, so nothing
/// from a folder's name or a reason can step out of the comment into the code.
pub(crate) fn one_line(s: &str) -> String {
    crate::term::visible(&s.replace(['\n', '\r'], " "), false).0
}

/// The console an entry's code ran in: SQL ran through R's or Python's corral_sql.
fn console_of(e: &Value) -> &str {
    match e.get("lang").str() {
        Some("sql") => e.get("console").str().unwrap_or("r"),
        Some(l) => l,
        None => "r",
    }
}

/// "+588" or "-588".
fn signed(d: i64) -> String {
    let n = crate::i18n::thousands(d.unsigned_abs());
    if d < 0 { format!("-{n}") } else { format!("+{n}") }
}

/// The changes an agent hears about right after its request (crate::eval): tables that
/// were there before and gained or lost rows or columns, or went away. Not the ones it
/// made, nor those replaced in the same shape, which every mutate() would add.
pub(crate) fn changes_for_agent(changes: &Value) -> Vec<String> {
    let kept: Vec<Value> = changes.arr().iter().filter(|c| {
        let (b, a) = (c.get("before"), c.get("after"));
        !b.is_null() && b != a
    }).cloned().collect();
    change_lines(&json::obj(vec![("changes", Value::Arr(kept))]))
}

/// One line for each change an entry's request made to the data ("changes": what the
/// console measured), such as "sales: 10,000 → 9,412 rows (-588)".
fn change_lines(e: &Value) -> Vec<String> {
    let thousands = crate::i18n::thousands;
    e.get("changes").arr().iter().filter_map(|c| {
        let name = one_line(c.get("name").str()?);
        let dims = |k: &str| {
            let a = c.get(k).arr();
            (a.len() == 2).then(|| (a[0].num().unwrap_or(0.0) as u64, a[1].num().unwrap_or(0.0) as u64))
        };
        let shape = |(r, k): (u64, u64)| format!("{} × {}", thousands(r), thousands(k));
        Some(match (dims("before"), dims("after")) {
            (None, Some(a)) => trf!("{name}: new, {}", "{name}: nuevo, {}", shape(a)),
            (Some(b), None) => trf!("{name}: removed (it was {})", "{name}: eliminado (era {})", shape(b)),
            (Some(b), Some(a)) if b == a => trf!("{name}: changed, same shape ({})", "{name}: cambió, misma forma ({})", shape(a)),
            (Some(b), Some(a)) => {
                let mut parts = Vec::new();
                if b.0 != a.0 {
                    let d = signed(a.0 as i64 - b.0 as i64);
                    parts.push(trf!("{} → {} rows ({d})", "{} → {} filas ({d})", thousands(b.0), thousands(a.0)));
                }
                if b.1 != a.1 {
                    let d = signed(a.1 as i64 - b.1 as i64);
                    parts.push(trf!("{} → {} columns ({d})", "{} → {} columnas ({d})", thousands(b.1), thousands(a.1)));
                }
                format!("{name}: {}", parts.join(", "))
            }
            (None, None) => return None,
        })
    }).collect()
}

/// A size in bytes as people read it: 820 B, 12 KB, 3.4 MB, 1.2 GB.
pub(crate) fn size_text(n: u64) -> String {
    let one = |x: f64, unit: &str| {
        let t = if x < 10.0 { format!("{x:.1}") } else { format!("{x:.0}") };
        format!("{} {unit}", if crate::i18n::es() { t.replace('.', ",") } else { t })
    };
    match n {
        n if n < 1024 => format!("{n} B"),
        n if n < 1 << 20 => format!("{} KB", n.div_ceil(1024)),
        n if n < 1 << 30 => one(n as f64 / (1u64 << 20) as f64, "MB"),
        n => one(n as f64 / (1u64 << 30) as f64, "GB"),
    }
}

/// Whether a file of an entry's `files` is outside its project: those are kept by their
/// whole path (crate::elsewhere), the project's by their path in it.
fn is_elsewhere(f: &Value) -> bool {
    f.get("path").str().is_some_and(|p| p.starts_with('/'))
}

/// One line for each file an entry's request wrote, changed or removed ("files": what
/// Corral listed before and after it), such as "results/t1.csv: new, 12 KB"; one outside
/// the project by its whole path, "~/shared/t1.csv: new, 12 KB".
pub(crate) fn file_lines(e: &Value) -> Vec<String> {
    let mut out: Vec<String> = e.get("files").arr().iter().filter_map(|f| {
        let path = one_line(f.get("path").str()?);
        let path = if is_elsewhere(f) { crate::profile::short(Path::new(&path)) } else { path };
        let size = f.get("size").num().map(|s| size_text(s as u64)).unwrap_or_default();
        Some(match f.get("change").str()? {
            "new" => trf!("{path}: new, {size}", "{path}: nuevo, {size}"),
            "changed" => trf!("{path}: changed, {size}", "{path}: cambió, {size}"),
            "removed" => trf!("{path}: removed", "{path}: eliminado"),
            _ => return None,
        })
    }).collect();
    let more = e.get("files_more").num().unwrap_or(0.0) + e.get("outside_more").num().unwrap_or(0.0);
    if more > 0.0 {
        let n = more;
        out.push(trf!("and {} more files", "y {} archivos más", n as u64));
    }
    if !out.is_empty() && !e.get("alongside").arr().is_empty() {
        out.push(tr("another console's request or another job was running at the same time, and may have written some of these",
                    "otra petición u otro trabajo corría al mismo tiempo, y puede haber escrito algunos de estos").into());
    }
    if let Some(from) = code_from_outside(e) {
        out.push(trf!("its code runs a script from outside the project ({from}): the project's scripts may not make these files again",
                      "su código corre un script de fuera del proyecto ({from}): puede que los scripts del proyecto no vuelvan a hacer estos archivos"));
    }
    out
}

/// The scripts outside the project an entry's request ran (crate::risk::scripts_outside),
/// when it wrote or changed the project's files with them.
fn code_from_outside(e: &Value) -> Option<String> {
    let scripts: Vec<String> = e.get("code_outside").arr().iter().filter_map(Value::str).map(one_line).collect();
    let wrote = e.get("files").arr().iter().any(|f| !is_elsewhere(f) && matches!(f.get("change").str(), Some("new" | "changed")));
    (wrote && !scripts.is_empty()).then(|| scripts.join(", "))
}

/// One line for each check an entry's request ran (stopifnot in R, assert in Python),
/// held or not: "check held: one row per patient", "check failed: x > 0 (x > 0 is not TRUE)";
/// and one for those past the first 100, which weren't listed.
fn check_lines(e: &Value) -> Vec<String> {
    let mut out = checks_where(e, |_| true);
    let more = e.get("checks_more");
    let (h, f) = (more.get("held").num().unwrap_or(0.0) as u64, more.get("failed").num().unwrap_or(0.0) as u64);
    if h + f > 0 {
        out.push(trf!("and {} more not listed ({h} held, {f} failed)", "y {} más sin listar ({h} cumplidas, {f} fallidas)", h + f));
    }
    out
}

/// Whether an entry's request kept the result's values from the agent: its output was
/// structure, or review the user kept to themselves.
fn values_kept(e: &Value) -> bool {
    match e.get("output").str() {
        Some("structure") => true,
        Some("review") => e.get("shared") != &Value::Bool(true),
        _ => false,
    }
}

/// Whether what this run prints about `e` leaves out what its request kept from the agent
/// (the checks' messages, the warnings' text): when an agent reads the audit, as the skill
/// has it do with --checks, it mustn't get what its output kept away.
fn hide_values(e: &Value) -> bool {
    static AGENT: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    values_kept(e) && *AGENT.get_or_init(crate::theme::agent_caller)
}

/// An entry as the agent may read it: without what its request kept from the agent.
pub(crate) fn for_agent(mut e: Value) -> Value {
    let checks: Vec<Value> = e.get("checks").arr().iter().map(|c| {
        let mut c = c.clone();
        c.remove("why");
        c
    }).collect();
    if !checks.is_empty() {
        e.set("checks", Value::Arr(checks));
    }
    let warnings = e.get("warnings").arr().len();
    if warnings > 0 {
        e.remove("warnings");
        e.set("warnings_not_shown", (warnings as f64).into());
    }
    e
}

/// The lines of an entry's checks that held (`true`) or failed (`false`).
pub(crate) fn check_lines_that(e: &Value, held: bool) -> Vec<String> {
    checks_where(e, |c| (c.get("ok") == &Value::Bool(true)) == held)
}

fn checks_where(e: &Value, keep: impl Fn(&Value) -> bool) -> Vec<String> {
    let hide = hide_values(e);
    e.get("checks").arr().iter().filter(|c| keep(c)).filter_map(|c| {
        let label = one_line(c.get("check").str()?);
        Some(match (c.get("ok"), c.get("why").str().filter(|_| !hide)) {
            (Value::Bool(true), _) => trf!("check held: {label}", "comprobación cumplida: {label}"),
            (_, Some(why)) if one_line(why) != label => trf!("check failed: {label} ({})", "comprobación fallida: {label} ({})", one_line(why)),
            _ => trf!("check failed: {label}", "comprobación fallida: {label}"),
        })
    }).collect()
}

/// How many of an entry's checks held and failed, those past the first 100 too.
pub(crate) fn check_counts(e: &Value) -> (usize, usize) {
    let held = e.get("checks").arr().iter().filter(|c| c.get("ok") == &Value::Bool(true)).count();
    let more = |k: &str| e.get("checks_more").get(k).num().unwrap_or(0.0) as usize;
    (held + more("held"), e.get("checks").arr().len() - held + more("failed"))
}

/// What the agent hears about its request's checks: one line with how many held, and each
/// one that failed, by its label (code the agent wrote); with `restricted` output, without
/// what R said when it failed, which can carry the data's values.
pub(crate) fn checks_for_agent(e: &Value, restricted: bool) -> Vec<String> {
    let (held, failed) = check_counts(e);
    if held + failed == 0 {
        return Vec::new();
    }
    let mut out = vec![trf!("[corral] checks recorded: {held} held, {failed} failed (corral audit --checks)",
                            "[corral] comprobaciones registradas: {held} cumplidas, {failed} fallidas (corral audit --checks)")];
    let failed_lines = if restricted { check_lines_that(&for_agent(e.clone()), false) } else { check_lines_that(e, false) };
    out.extend(failed_lines.into_iter().map(|l| format!("[corral] {l}")));
    out
}

/// What the session and the folder measured about an entry's request, besides shapes and
/// files: the checks that failed, its warnings, random numbers drawn with no seed set in
/// the session, and a project whose files couldn't be listed, or only in part.
fn fact_lines(e: &Value) -> Vec<String> {
    let mut out: Vec<String> = check_lines_that(e, false);
    if hide_values(e) {
        let n = e.get("warnings").arr().len();
        if n > 0 {
            out.push(trf!("{n} warning(s), not shown: its output was restricted", "{n} advertencia(s), sin mostrar: su salida era restringida"));
        }
    } else {
        out.extend(e.get("warnings").arr().iter().filter_map(|w| w.str())
            .map(|w| trf!("warning: {}", "advertencia: {}", one_line(w))));
    }
    if e.get("random").str() == Some("unseeded") {
        out.push(tr("random numbers with no seed set in the session: it won't come out the same when run again",
                    "números aleatorios sin semilla fijada en la sesión: no saldrá igual al correrlo de nuevo").into());
    }
    match e.get("files_unmeasured").str() {
        Some("too many files") => out.push(trf!("the project's files weren't listed: more than {}", "los archivos del proyecto no se listaron: más de {}",
                                                crate::i18n::thousands(crate::files::MAX_FILES as u64))),
        Some("slow") => out.push(trf!("the project's files weren't listed: listing them took longer than {} ms", "los archivos del proyecto no se listaron: listarlos tardaba más de {} ms",
                                      crate::files::BUDGET.as_millis())),
        Some("partial") => {
            let n = e.get("folders_unread").num().unwrap_or(0.0) as u64;
            out.push(trf!("the project's files were listed only in part: {n} folder(s) couldn't be read, and what changed in them isn't known",
                          "los archivos del proyecto se listaron solo en parte: {n} carpeta(s) no se pudieron leer, y no se sabe qué cambió en ellas"));
        }
        Some(_) => out.push(tr("the project's files couldn't be read", "no se pudieron leer los archivos del proyecto").into()),
        None => {}
    }
    if let Some(n) = e.get("outside_unread").num().map(|n| n as u64) {
        out.push(trf!("{n} folder(s) outside the project couldn't be read in time: what changed there isn't known",
                      "{n} carpeta(s) de fuera del proyecto no se alcanzaron a leer: no se sabe qué cambió ahí"));
    }
    out
}

/// What Corral recorded of an entry's request, for a reviewer (crate::turn): shape changes,
/// files, checks, warnings and unseeded random numbers. A check's message and a warning's
/// text only when neither the user's rules now (`restricted`) nor the request's own output
/// kept values from agents.
pub(crate) fn recorded_for_review(e: &Value, restricted: bool) -> Vec<String> {
    let hide = restricted || values_kept(e);
    let mut out = change_lines(e);
    out.extend(file_lines(e));
    out.extend(e.get("checks").arr().iter().filter_map(|c| {
        let label = one_line(c.get("check").str()?);
        Some(match (c.get("ok"), c.get("why").str().filter(|_| !hide)) {
            (Value::Bool(true), _) => trf!("check held: {label}", "comprobación cumplida: {label}"),
            (_, Some(why)) if one_line(why) != label => trf!("check failed: {label} ({})", "comprobación fallida: {label} ({})", one_line(why)),
            _ => trf!("check failed: {label}", "comprobación fallida: {label}"),
        })
    }));
    let warnings = e.get("warnings").arr();
    if hide && !warnings.is_empty() {
        out.push(trf!("{} warning(s), whose text the user's rules keep from agents", "{} advertencia(s), cuyo texto las reglas del usuario guardan de los agentes", warnings.len()));
    } else {
        out.extend(warnings.iter().filter_map(|w| w.str()).take(20).map(|w| trf!("warning: {}", "advertencia: {}", one_line(w))));
    }
    if e.get("random").str() == Some("unseeded") {
        out.push(tr("random numbers with no seed set in the session", "números aleatorios sin semilla fijada en la sesión").into());
    }
    out
}

/// Everything measured about an entry's request, for the reports and the script: shape
/// changes, files, the databases a run asked, the checks that held, and the session's facts.
fn measured_lines(e: &Value) -> Vec<String> {
    let databases = crate::queries::lines(e).into_iter().map(|l| trf!("database: {l}", "base de datos: {l}"));
    change_lines(e).into_iter().chain(file_lines(e)).chain(databases).chain(check_lines_that(e, true)).chain(fact_lines(e)).collect()
}

/// The packages the session saw in use over `entries`, each "name version" once, in the
/// order they were first seen (R's or Python's own version first).
fn packages(entries: &[&Value]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for p in entries.iter().flat_map(|e| e.get("loaded").arr()).filter_map(|p| p.str()) {
        if !out.iter().any(|o| o == p) {
            out.push(one_line(p));
        }
    }
    out
}

/// `corral audit --noted`: what agents' requests did without asking, request by request,
/// for the console in view's session or, with `today` or without one that made requests,
/// for today's.
fn noted_text(today: bool) -> String {
    let c = chosen(today);
    let title = if let Some(s) = &c.session {
        let lang = if session_lang(s) == "python" { "Python" } else { "R" };
        let cwd = s.get("cwd").str().map(|c| crate::profile::short(std::path::Path::new(c))).unwrap_or_default();
        trf!("What agents did without asking in this {lang} session ({cwd})", "Lo que los agentes hicieron sin preguntar en esta sesión de {lang} ({cwd})")
    } else {
        let day = &c.day;
        let mut title = trf!("What agents did without asking today ({day}), in every console", "Lo que los agentes hicieron sin preguntar hoy ({day}), en todas las consolas");
        if !today && c.here.is_some() {
            title = trf!("This session has no agent requests yet. {title}", "Esta sesión todavía no tiene peticiones de agentes. {title}");
        }
        title
    };
    let refs: Vec<&Value> = c.entries.iter().collect();
    noted_report(&title, &refs, c.session.is_some())
}

/// The report `--noted` prints: each request that ran without asking and had something
/// noted, with what was noted, how the data's shape changed and its code's first line.
fn noted_report(title: &str, entries: &[&Value], session: bool) -> String {
    let mut out = format!("{title}\n");
    let unasked: Vec<&&Value> = entries.iter().filter(|e| executed(e) && !was_asked(e)).collect();
    let with_noted = unasked.iter().filter(|e| !noted(e).is_empty()).count();
    // Also one you approved, when the session measured something about it (a warning).
    let shown: Vec<&&Value> = entries.iter().filter(|e| executed(e)
        && ((!was_asked(e) && !noted(e).is_empty()) || !fact_lines(e).is_empty())).collect();
    if shown.is_empty() {
        out += &format!("\n{}\n", if unasked.is_empty() { tr("No agent request ran without asking.", "Ninguna petición de agentes corrió sin preguntar.") }
                       else { tr("Nothing was noted for them.", "No se anotó nada para ellas.") });
        return out;
    }
    for e in &shown {
        let time = e.get("time").str().and_then(|t| t.get(11..19)).unwrap_or("");
        let pane = e.get("agent_pane").str().map(|p| trf!("pane {p}", "panel {p}")).unwrap_or_else(|| tr("outside herdr", "fuera de herdr").into());
        let how = if was_asked(e) { trf!(" · {}", " · {}", tr("approved by you", "aprobada por ti")) } else { String::new() };
        out += &format!("\n{}\n", one_line(&format!("{time} · {pane}{how}")));
        let noted = if was_asked(e) { Vec::new() } else { noted(e) };
        for line in noted.iter().chain(measured_lines(e).iter()) {
            out += &format!("  {}\n", one_line(line));
        }
        let code = e.get("code").str().unwrap_or("");
        let mut first = one_line(code.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim());
        if code.trim().lines().count() > 1 {
            first += " …";
        }
        let first: String = if first.chars().count() > 90 { first.chars().take(89).collect::<String>() + "…" } else { first };
        out += &format!("  › {first}\n");
    }
    let script = if session { "corral audit --script" } else { "corral audit --script --today" };
    out += &format!("\n{}\n", trf!("{} of {} requests that ran without asking had something noted. Their code: {script}",
                                   "{} de {} peticiones que corrieron sin preguntar tuvieron algo anotado. Su código: {script}", with_noted, unasked.len()));
    out += &format!("{}\n", tr("Noted is what Corral reads in the code by name; the agent's summary should say why each choice was made. Warnings, files and random numbers are what the session and the folder measured.",
                              "Lo anotado es lo que Corral lee en el código por nombre; el resumen del agente debería decir por qué se tomó cada decisión. Las advertencias, los archivos y los números aleatorios son lo que midieron la sesión y la carpeta."));
    out
}

/// `corral audit --checks`: the checks agents' requests ran, request by request, each held
/// or failed, for the console in view's session or, with `today` or without one that made
/// requests, for today's: the record of what was verified, as the session ran it.
fn checks_text(today: bool) -> String {
    let c = chosen(today);
    let mut out = if let Some(s) = &c.session {
        let lang = if session_lang(s) == "python" { "Python" } else { "R" };
        let cwd = s.get("cwd").str().map(|c| crate::profile::short(std::path::Path::new(c))).unwrap_or_default();
        trf!("What agents checked in this {lang} session ({cwd})", "Lo que comprobaron los agentes en esta sesión de {lang} ({cwd})")
    } else {
        let day = &c.day;
        let mut title = trf!("What agents checked today ({day}), in every console", "Lo que comprobaron los agentes hoy ({day}), en todas las consolas");
        if !today && c.here.is_some() {
            title = trf!("This session has no agent requests yet. {title}", "Esta sesión todavía no tiene peticiones de agentes. {title}");
        }
        title
    };
    out += "\n";
    let ran: Vec<&Value> = c.entries.iter().filter(|e| executed(e)).collect();
    let checked: Vec<&&Value> = ran.iter().filter(|e| !e.get("checks").arr().is_empty()).collect();
    if checked.is_empty() {
        out += &format!("\n{}\n", if ran.is_empty() { tr("No agent requests ran.", "No corrió ninguna petición de agentes.") }
                       else { tr("No checks were recorded for their requests.", "No se registraron comprobaciones en sus peticiones.") });
    } else {
        let (mut held, mut failed) = (0, 0);
        for e in &checked {
            let time = e.get("time").str().and_then(|t| t.get(11..19)).unwrap_or("");
            let pane = e.get("agent_pane").str().map(|p| trf!("pane {p}", "panel {p}")).unwrap_or_else(|| tr("outside herdr", "fuera de herdr").into());
            out += &format!("\n{}\n", one_line(&format!("{time} · {pane}")));
            for line in check_lines(e) {
                out += &format!("  {line}\n");
            }
            let (h, f) = check_counts(e);
            held += h;
            failed += f;
        }
        let script = if c.session.is_some() { "corral audit --script" } else { "corral audit --script --today" };
        out += &format!("\n{}\n", trf!("{held} held and {failed} failed, in {} of {} requests. Their code: {script}",
                                       "{held} cumplidas y {failed} fallidas, en {} de {} peticiones. Su código: {script}", checked.len(), ran.len()));
    }
    out += &format!("{}\n", tr("Recorded as the session ran them: each stopifnot() in R and each assert in Python in an agent's request, with whether it held. A check written another way (if (...) stop(), testthat, pointblank) runs as usual but isn't counted here.",
                              "Registradas tal como las corrió la sesión: cada stopifnot() en R y cada assert en Python en una petición de un agente, con si se cumplió. Una comprobación escrita de otra forma (if (...) stop(), testthat, pointblank) corre igual pero no se cuenta aquí."));
    out
}

/// `corral audit --changes`: what agents' requests changed in the data, request by
/// request, for the console in view's session or, with `today` or without one that made
/// requests, for today's. Only shapes are measured, so a value changed in place, in an
/// object of the same shape, doesn't show.
fn changes_text(today: bool) -> String {
    let c = chosen(today);
    let mut out = if let Some(s) = &c.session {
        let lang = if session_lang(s) == "python" { "Python" } else { "R" };
        let cwd = s.get("cwd").str().map(|c| crate::profile::short(std::path::Path::new(c))).unwrap_or_default();
        trf!("What agents changed in the data and the project's files in this {lang} session ({cwd})",
             "Lo que los agentes cambiaron en los datos y los archivos del proyecto en esta sesión de {lang} ({cwd})")
    } else {
        let day = &c.day;
        let mut title = trf!("What agents changed in the data and the project's files today ({day}), in every console",
                             "Lo que los agentes cambiaron en los datos y los archivos del proyecto hoy ({day}), en todas las consolas");
        if !today && c.here.is_some() {
            title = trf!("This session has no agent requests yet. {title}", "Esta sesión todavía no tiene peticiones de agentes. {title}");
        }
        title
    };
    out += "\n";
    let ran: Vec<&Value> = c.entries.iter().filter(|e| executed(e)).collect();
    let lines = |e: &Value| change_lines(e).into_iter().chain(file_lines(e)).collect::<Vec<_>>();
    let changed: Vec<&&Value> = ran.iter().filter(|e| !lines(e).is_empty()).collect();
    if changed.is_empty() {
        // A request that timed out, or one from before this was measured, has nothing
        // recorded: that isn't proof its data stayed the same.
        out += &format!("\n{}\n", if ran.is_empty() { tr("No agent requests ran.", "No corrió ninguna petición de agentes.") }
                       else { tr("No changes of shape or files were recorded for their requests.",
                                 "No se registraron cambios de forma ni de archivos en sus peticiones.") });
        return out;
    }
    for e in &changed {
        let time = e.get("time").str().and_then(|t| t.get(11..19)).unwrap_or("");
        let pane = e.get("agent_pane").str().map(|p| trf!("pane {p}", "panel {p}")).unwrap_or_else(|| tr("outside herdr", "fuera de herdr").into());
        let how = if was_asked(e) { tr("approved by you", "aprobada por ti") } else { tr("ran without asking", "corrió sin preguntar") };
        out += &format!("\n{}\n", one_line(&format!("{time} · {pane} · {how}")));
        for line in lines(e) {
            out += &format!("  {line}\n");
        }
    }
    let script = if c.session.is_some() { "corral audit --script" } else { "corral audit --script --today" };
    out += &format!("\n{}\n", trf!("{} of {} requests recorded changes. Their code: {script}",
                                   "{} de {} peticiones registraron cambios. Su código: {script}", changed.len(), ran.len()));
    out += &format!("{}\n", tr("Only shapes are measured: a value changed in place, in an object of the same shape, doesn't show here. Files are those in the session's folder that changed while the request ran, yours included; `corral audit --json` has each one's SHA-256.",
                              "Solo se mide la forma: un valor cambiado en el lugar, en un objeto de la misma forma, no aparece aquí. Los archivos son los de la carpeta de la sesión que cambiaron mientras corría la petición, también los tuyos; `corral audit --json` tiene el SHA-256 de cada uno."));
    out
}

/// The scripts in `lang` an entry of what agents ran outside Corral names.
fn outside_scripts<'a>(e: &'a Value, lang: &str) -> Vec<&'a Value> {
    if e.get("decision").str() != Some("outside") {
        return Vec::new();
    }
    e.get("scripts").arr().iter().filter(|s| crate::outside::script_lang(s) == Some(lang)).collect()
}

/// The code agents ran among `entries`, in order, as a script in `lang` ("r" or
/// "python"): each request under a comment with its time, its pane and how it came to run.
/// Refused requests, and ones that didn't run, are left out; the header says how many,
/// and how many ran in the other language. A script file an agent ran outside Corral, in
/// a process of its own, is a comment where it ran that names the copy kept of it. `about`
/// names where they come from.
fn script_text(entries: &[Value], lang: &str, about: &str) -> String {
    let ran: Vec<&Value> = entries.iter().filter(|e| executed(e)).collect();
    let timed_out = ran.iter().filter(|e| console_of(e) == lang && open(e) && !is_job(e)).count();
    let mine: Vec<&&Value> = ran.iter().filter(|e| console_of(e) == lang && in_script(e)).collect();
    let other = ran.iter().filter(|e| console_of(e) != lang).count();
    // Requests only: not the lines of what agents did outside Corral, or of reviews and settings.
    let not_run = entries.iter().filter(|e| !executed(e) && e.get("decision").str() != Some("outside") && other_kind(e).is_none()).count();
    let time = |e: &Value| e.get("time").str().and_then(|t| t.get(11..19)).unwrap_or("").to_string();
    let asked = mine.iter().filter(|e| was_asked(e)).count();
    let about = one_line(about);
    // Python reads an encoding declaration in a file's first two lines: its own first, so
    // nothing in a folder's name on the next line can pick another one.
    let mut out = if lang == "python" { "# coding: utf-8\n".to_string() } else { String::new() };
    out += &format!("# {}\n", trf!("The code agents ran {about}, from Corral's audit log, in the order it ran.",
                                          "El código que corrieron los agentes {about}, del registro de auditoría de Corral, en el orden en que corrió."));
    if let (Some(a), Some(b)) = (mine.first(), mine.last()) {
        out += &format!("# {}\n", trf!("{} to {} · {} requests: {} ran without asking, {asked} approved by you.",
                                       "{} a {} · {} peticiones: {} sin preguntar, {asked} aprobadas por ti.",
                                       time(a), time(b), mine.len(), mine.len() - asked));
    }
    if not_run > 0 {
        out += &format!("# {}\n", trf!("{not_run} refused or not run aren't here: corral audit --summary lists them.",
                                       "{not_run} rechazadas o que no corrieron no están aquí: corral audit --summary las muestra."));
    }
    if timed_out > 0 {
        out += &format!("# {}\n", trf!("{timed_out} the agent stopped waiting for aren't here: they may have run in part, or not at all.",
                                       "{timed_out} que el agente dejó de esperar no están aquí: pueden haber corrido en parte, o nada."));
    }
    // What it ran with, for running it again: the versions the session saw.
    let seen = packages(&mine.iter().map(|e| **e).collect::<Vec<_>>());
    if !seen.is_empty() {
        out += &format!("# {}\n", one_line(&trf!("Packages in use: {}", "Paquetes en uso: {}", seen.join(", "))));
    }
    if other > 0 {
        let (name, flag) = if lang == "r" { ("Python", "python") } else { ("R", "r") };
        out += &format!("# {}\n", trf!("{other} {name} requests aren't here: corral audit --script --lang {flag}",
                                       "{other} peticiones de {name} no están aquí: corral audit --script --lang {flag}"));
    }
    let outside = entries.iter().map(|e| outside_scripts(e, lang).len()).sum::<usize>();
    if outside > 0 {
        out += &format!("# {}\n", trf!("{outside} script files agents ran outside Corral, each in a process of its own, are comments where they ran, with the copy kept of each.",
                                       "{outside} archivos de script que los agentes corrieron fuera de Corral, cada uno en un proceso propio, son comentarios donde corrieron, con la copia guardada de cada uno."));
    }
    let apart = ran.iter().filter(|e| console_of(e) == lang && is_job(e)).count();
    if apart > 0 {
        out += &format!("# {}\n", trf!("{apart} ran apart from the session (corral run), each in a process of its own: they are comments where they started.",
                                       "{apart} corrieron aparte de la sesión (corral run), cada uno en un proceso propio: son comentarios donde partieron."));
    }
    for e in entries {
        if executed(e) && is_job(e) && console_of(e) == lang {
            out += &job_block(e);
            continue;
        }
        let scripts = outside_scripts(e, lang);
        if !scripts.is_empty() {
            out += &outside_block(e, &scripts);
            continue;
        }
        if !(in_script(e) && console_of(e) == lang) {
            continue;
        }
        let mut how = if was_asked(e) {
            let why: Vec<&str> = e.get("why").arr().iter().filter_map(|w| w.str()).collect();
            if why.is_empty() { tr("approved by you", "aprobada por ti").to_string() }
            else { trf!("approved by you: it {}", "aprobada por ti: {}", why.join("; ")) }
        } else if !e.get("allowed").arr().is_empty() {
            let kinds: Vec<String> = e.get("allowed").arr().iter().filter_map(|k| k.str().map(String::from)).collect();
            trf!("ran without asking: you had allowed {}", "corrió sin preguntar: ya habías permitido {}", crate::profile::allows_words(&kinds))
        } else {
            tr("ran without asking", "corrió sin preguntar").to_string()
        };
        // What the balanced profile noted without asking (writes files, drops missing values…).
        let noted = noted(e);
        if !was_asked(e) && !noted.is_empty() {
            how += &trf!("; noted: {}", "; anotado: {}", crate::term::visible(&noted.join("; "), false).0);
        }
        if e.get("lang").str() == Some("sql") {
            how += " · SQL";
        }
        if e.get("status").str() == Some("error") {
            how += tr(" · ended in an error", " · terminó con error");
        }
        let pane = e.get("agent_pane").str().map(|p| trf!("pane {p}", "panel {p}")).unwrap_or_else(|| tr("outside herdr", "fuera de herdr").into());
        // One comment line, whatever the reasons hold.
        let head = one_line(&format!("{} · {pane} · {how}", time(e)));
        let changes: String = measured_lines(e).iter().map(|l| format!("#   {l}\n")).collect();
        let code = e.get("code").str().unwrap_or("");
        out += &format!("\n# {head}\n{changes}{code}{}", if code.ends_with('\n') { "" } else { "\n" });
    }
    out
}

/// The comment for a job: when, in which pane, the command or the code it ran, how it
/// ended, what it changed, and where the copy of its script is.
fn job_block(e: &Value) -> String {
    let time = e.get("time").str().and_then(|t| t.get(11..19)).unwrap_or("");
    let pane = e.get("agent_pane").str().map(|p| trf!("pane {p}", "panel {p}")).unwrap_or_else(|| tr("outside herdr", "fuera de herdr").into());
    let how = match e.get("status").str() {
        Some("error") => tr(" · ended in an error", " · terminó con error"),
        Some("stopped") => tr(" · stopped before its end", " · detenido antes de terminar"),
        Some("running") => tr(" · its end isn't in the log", " · su final no está en el registro"),
        _ => "",
    };
    let mut lines = vec![trf!("{time} · {pane} · apart from the session, in a process of its own{how}", "{time} · {pane} · aparte de la sesión, en un proceso propio{how}")];
    lines.extend(measured_lines(e).into_iter().map(|l| format!("  {l}")));
    lines.extend(e.get("scripts").arr().iter().filter_map(crate::outside::kept_copy)
        .map(|c| trf!("  its script as it ran: {}", "  su script como corrió: {}", crate::profile::short(&c))));
    // What the console went on with: corral_kept("fit") in a later request is this one's.
    let kept = crate::kept::names_in(e.get("kept"));
    if !kept.is_empty() {
        lines.push(trf!("  kept for the console (corral_kept): {}", "  guardó para la consola (corral_kept): {}", kept.join(", ")));
    }
    let code = e.get("code").str().unwrap_or("").trim_end();
    let mut out = String::from("\n");
    for l in lines.iter().map(String::as_str).chain(code.lines()) {
        out += &format!("# {}\n", one_line(l));
    }
    out
}

/// The comment for script files an agent ran outside Corral: when, in which pane, with
/// what, and where the copy of each is (or why there is none).
fn outside_block(e: &Value, scripts: &[&Value]) -> String {
    let time = e.get("time").str().and_then(|t| t.get(11..19)).unwrap_or("");
    let pane = e.get("agent_pane").str().map(|p| trf!("pane {p}", "panel {p}")).unwrap_or_else(|| tr("outside herdr", "fuera de herdr").into());
    // Lines before scripts named what ran them: the command's program, when it ran one.
    let runs = e.get("runs").arr();
    let only = if runs.len() == 1 { runs[0].str() } else { None };
    let mut out = String::new();
    for s in scripts {
        let path = s.get("path").str().unwrap_or("");
        let with = s.get("with").str().or(only).map(|w| format!("{w} ")).unwrap_or_default();
        let head = trf!("{time} · {pane} · outside Corral, in a process of its own: {with}{path}",
                        "{time} · {pane} · fuera de Corral, en un proceso propio: {with}{path}");
        let sha = s.get("sha256").str().unwrap_or("");
        let large = s.get("bytes").num().is_some_and(|b| b > 1_048_576.0);
        let copy = match (crate::outside::copy_path(s), crate::outside::kept_copy(s)) {
            _ if s.get("missing") == &Value::Bool(true) => tr("It wasn't there when the turn ended: no copy kept.", "No estaba cuando terminó el turno: no hay copia.").to_string(),
            (_, Some(c)) => trf!("As it was when the turn ended: {}", "Como estaba al terminar el turno: {}", crate::profile::short(&c)),
            (Some(_), None) => trf!("Its copy is no longer kept (audit_days); its SHA-256: {sha}", "Su copia ya no se guarda (audit_days); su SHA-256: {sha}"),
            (None, _) if large => trf!("No copy kept (larger than 1 MB); its SHA-256: {sha}", "Sin copia (pesa más de 1 MB); su SHA-256: {sha}"),
            (None, _) => trf!("No copy kept: it couldn't be written; its SHA-256: {sha}", "Sin copia: no se pudo escribir; su SHA-256: {sha}"),
        };
        out += &format!("\n# {}\n# {}\n", one_line(&head), one_line(&copy));
        if s.get("edited_after") == &Value::Bool(true) {
            out += &format!("# {}\n", tr("The agent changed it after it ran: the copy may not be what ran.",
                                          "El agente lo cambió después de correrlo: la copia puede no ser lo que corrió."));
        }
    }
    out
}

/// Write `text` as a new agents-<stamp>.<ext> in `folder`, readable only by you (the code
/// comes from the private audit log): a name nobody else took, claimed before it is written,
/// and removed again if the write fails, so no half script is left.
fn save_new(folder: &std::path::Path, ext: &str, text: &str) -> Result<PathBuf, String> {
    use std::os::unix::fs::OpenOptionsExt;
    let stamp = env::stamp();
    for n in 1.. {
        let name = if n == 1 { format!("agents-{stamp}.{ext}") } else { format!("agents-{stamp}-{n}.{ext}") };
        let path = folder.join(name);
        match std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path) {
            Ok(mut f) => {
                if let Err(e) = f.write_all(text.as_bytes()).and_then(|_| f.flush()) {
                    let _ = std::fs::remove_file(&path);
                    return Err(format!("{}: {e}", path.display()));
                }
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("{}: {e}", path.display())),
        }
    }
    unreachable!()
}

/// What saving says: which requests went in, as the script's header names them (this
/// session, or today's in every console), and where the file is.
fn saved_message(about: &str, shown: &str) -> String {
    trf!("The code agents ran {about}, saved to {shown}", "El código que corrieron los agentes {about}, guardado en {shown}")
}

/// `corral audit --script [--save] [--today] [--lang r|python]`.
fn script_command(today: bool, lang: Option<&str>, save: bool) -> Result<(), String> {
    let c = chosen(today);
    let from_palette = std::env::var_os("HERDR_PLUGIN_ID").is_some();
    // The session's language; for today's, the one most of the code ran in.
    let lang = lang.map(String::from).unwrap_or_else(|| match &c.session {
        Some(s) => session_lang(s).into(),
        None => {
            // Script files agents ran outside Corral count too.
            let ran: Vec<&Value> = c.entries.iter().filter(|e| executed(e)).collect();
            let (out_py, out_r) = c.entries.iter().fold((0, 0), |(p, r), e| (p + outside_scripts(e, "python").len(), r + outside_scripts(e, "r").len()));
            let py = ran.iter().filter(|e| console_of(e) == "python").count() + out_py;
            if py * 2 > ran.len() + out_py + out_r { "python".into() } else { "r".into() }
        }
    });
    let about = match &c.session {
        Some(s) => {
            let cwd = s.get("cwd").str().map(|c| crate::profile::short(std::path::Path::new(c))).unwrap_or_default();
            trf!("in this session ({cwd})", "en esta sesión ({cwd})")
        }
        None => trf!("today ({}), in every console", "hoy ({}), en todas las consolas", c.day),
    };
    let ran = c.entries.iter().any(|e| (in_script(e) || executed(e) && is_job(e)) && console_of(e) == lang || !outside_scripts(e, &lang).is_empty());
    if !ran {
        let msg = tr("No code from agents to write: none ran here yet.", "No hay código de agentes que escribir: todavía no corrió nada aquí.");
        if from_palette {
            crate::problem::show(tr("Audit", "Auditoría"), msg);
            return Ok(());
        }
        return Err(msg.into());
    }
    let text = script_text(&c.entries, &lang, &about);
    if !save {
        // On a terminal, control characters in the code show written out instead of acting
        // on the screen; piped or saved, the script keeps the code exactly as it ran.
        use std::io::IsTerminal;
        if std::io::stdout().is_terminal() {
            for line in text.lines() {
                println!("{}", crate::term::visible(line, false).0);
            }
        } else {
            print!("{text}");
        }
        return Ok(());
    }
    // In the session's folder, next to the project it worked on; for a day's requests, the
    // folder of the pane in view (from the palette) or this command's.
    let folder = c.session.as_ref().and_then(|s| s.get("cwd").str().map(PathBuf::from))
        .or_else(|| env::plugin_context().get("focused_pane_cwd").str().map(PathBuf::from))
        .or_else(|| std::env::current_dir().ok()).unwrap_or_else(env::home);
    let path = save_new(&folder, if lang == "python" { "py" } else { "R" }, &text)?;
    let shown = crate::profile::short(&path);
    if from_palette {
        // Which requests went in (this session, or a whole day in every console) and where.
        env::notify(tr("Audit", "Auditoría"), &saved_message(&about, &shown));
    } else {
        println!("{}", saved_message(&about, &shown));
    }
    Ok(())
}

/// Whether the user was asked about an entry: the popup showed it (newer entries say so),
/// they refused it or didn't answer, or, before entries said so, every request asked.
fn was_asked(e: &Value) -> bool {
    e.get("asked") == &Value::Bool(true)
        || matches!(e.get("decision").str(), Some("refused") | Some("not approved"))
        || (e.get("asked").is_null() && e.get("access").str() == Some("ask") && e.get("decision").str() == Some("ran"))
}

/// The log's entries that aren't code for a console, by their kind: a script rerun from
/// scratch (verify), results approved to go out (approve), a decision to keep (decide), a
/// second agent's review, an agent's change to a setting. The digest counts them apart from the requests: they
/// neither ran in a console nor were kept from it.
fn other_kind(e: &Value) -> Option<&'static str> {
    match e.get("lang").str() {
        Some("verify") => Some("verify"),
        Some("approve") => Some("approve"),
        Some("review") => Some("review"),
        Some("decide") => Some("decide"),
        Some("setting") => Some("setting"),
        Some("turn") => Some("turn"),
        Some("gate") => Some("gate"),
        _ => None,
    }
}

/// The line that counts the entries that aren't requests, or nothing.
fn others_line(entries: &[&Value]) -> String {
    let count = |kind: &str| entries.iter().filter(|e| other_kind(e) == Some(kind)).count();
    let mut parts = Vec::new();
    for (kind, n) in ["verify", "approve", "review", "turn", "decide", "gate", "setting"].map(|k| (k, count(k))) {
        if n == 0 {
            continue;
        }
        parts.push(match kind {
            "verify" => trf!("{n} requests to rerun a script from scratch (corral verify)", "{n} pedidos de volver a correr un script desde cero (corral verify)"),
            "approve" => trf!("{n} approvals of results to go out (corral approve)", "{n} aprobaciones de resultados para salir (corral approve)"),
            "review" => trf!("{n} reviews by a second agent (corral review)", "{n} revisiones de un segundo agente (corral review)"),
            "decide" => trf!("{n} decisions of yours to keep in the project (corral decide)", "{n} decisiones tuyas para guardar en el proyecto (corral decide)"),
            "gate" => trf!("{n} shell commands of an agent's own with high-risk R or Python: you were asked, or had allowed it",
                           "{n} comandos de la propia terminal de un agente con R o Python de alto riesgo: se te preguntó, o lo habías autorizado"),
            "turn" => {
                // Concerns an earlier review raised that came up again, still open: a loop
                // that doesn't settle what it raises.
                let again: f64 = entries.iter().filter(|e| other_kind(e) == Some("turn")).filter_map(|e| e.get("repeats").num()).sum();
                match again as usize {
                    0 => trf!("{n} reviews of an agent's turn", "{n} revisiones del turno de un agente"),
                    r => trf!("{n} reviews of an agent's turn ({r} concerns raised before, still open)", "{n} revisiones del turno de un agente ({r} reparos planteados antes, aún abiertos)"),
                }
            }
            _ => trf!("{n} requests to change a setting", "{n} pedidos de cambiar un ajuste"),
        });
    }
    if parts.is_empty() {
        return String::new();
    }
    trf!("Besides: {}\n", "Además: {}\n", parts.join(", "))
}

/// What agents did outside Corral (crate::outside), as their own records of their tool
/// calls show it: commands that ran R, Python, DuckDB or a SQL client in their shell, the
/// scripts among them kept, and data files they opened, wrote or deleted themselves.
fn outside_lines(entries: &[&Value]) -> String {
    let ran: Vec<&str> = entries.iter().filter(|e| !e.get("runs").arr().is_empty()).filter_map(|e| e.get("code").str()).collect();
    let listed = |field: &str| {
        let mut files: Vec<&str> = Vec::new();
        for f in entries.iter().flat_map(|e| e.get(field).arr().iter().filter_map(Value::str)) {
            if !files.contains(&f) {
                files.push(f);
            }
        }
        files
    };
    let files = listed("reads");
    let mut changed = listed("writes");
    for f in listed("removes") {
        if !changed.contains(&f) {
            changed.push(f);
        }
    }
    let kept = entries.iter().flat_map(|e| e.get("scripts").arr()).filter(|s| crate::outside::kept_copy(s).is_some()).count();
    let unread: f64 = entries.iter().filter_map(|e| e.get("unread").num()).sum();
    if ran.is_empty() && files.is_empty() && changed.is_empty() && unread < 1.0 {
        return String::new();
    }
    let some = |items: &[&str]| {
        let shown: Vec<String> = items.iter().take(2).map(|c| {
            let c = one_line(c);
            if c.chars().count() > 40 { c.chars().take(39).collect::<String>() + "…" } else { c }
        }).collect();
        shown.join("; ") + if items.len() > 2 { "; …" } else { "" }
    };
    let mut out = String::new();
    if !ran.is_empty() {
        out += &trf!("Outside Corral: {} commands of the agents' ran R, Python, DuckDB or a SQL client in their own shell ({})\n",
                     "Fuera de Corral: {} comandos de los agentes corrieron R, Python, DuckDB o un cliente SQL en su propia shell ({})\n", ran.len(), some(&ran));
    }
    if kept > 0 {
        out += &trf!("Outside Corral: {kept} script files they ran are kept as they were: corral audit --script\n",
                     "Fuera de Corral: {kept} archivos de script que corrieron se guardaron como estaban: corral audit --script\n");
    }
    if !files.is_empty() {
        out += &trf!("Outside Corral: {} data files the agents opened themselves ({})\n",
                     "Fuera de Corral: {} archivos de datos que los agentes abrieron por su cuenta ({})\n", files.len(), some(&files));
    }
    if !changed.is_empty() {
        out += &trf!("Outside Corral: {} data files the agents wrote or deleted themselves ({})\n",
                     "Fuera de Corral: {} archivos de datos que los agentes escribieron o borraron por su cuenta ({})\n", changed.len(), some(&changed));
    }
    if unread >= 1.0 {
        out += &trf!("Outside Corral: {} tool calls of the agents' weren't read, too many in one turn\n",
                     "Fuera de Corral: {} llamadas de los agentes no se leyeron, demasiadas en un turno\n", unread as u64);
    }
    // What reached the model: a run or a read, in a sensitive project; a write alone didn't.
    let reached = |e: &Value| !e.get("runs").arr().is_empty() || !e.get("reads").arr().is_empty();
    if entries.iter().any(|e| reached(e) && e.get("sensitive") == &Value::Bool(true)) {
        out += tr("! In a sensitive project: whatever they returned went to the model without Corral's rules\n",
                  "! En un proyecto sensible: lo que hayan devuelto llegó al modelo sin las reglas de Corral\n");
    }
    out += tr("Each one is in corral audit, as outside.\n", "Cada uno está en corral audit, como outside.\n");
    out
}

/// The digest of `entries`, oldest first, under `title`.
fn digest(title: &str, entries: &[&Value]) -> String {
    let mut out = format!("{title}\n");
    // `corral audit --last N` counts every line in the log, so its hint below counts them all,
    // the line of a request's end too.
    let logged = entries.len() + entries.iter().filter(|e| !e.get("ended").is_null()).count();
    let (outside, entries): (Vec<&Value>, Vec<&Value>) = entries.iter().copied().partition(|e| e.get("decision").str() == Some("outside"));
    let (others, requests): (Vec<&Value>, Vec<&Value>) = entries.into_iter().partition(|e| other_kind(e).is_some());
    let entries: &[&Value] = &requests;
    if entries.is_empty() {
        out += tr("\nNo agent requests.\n", "\nNo hay peticiones de agentes.\n");
        out += &others_line(&others);
        out += &outside_lines(&outside);
        return out;
    }
    let time = |e: &Value| e.get("time").str().and_then(|t| t.get(11..16)).unwrap_or("").to_string();
    let decision = |e: &Value| e.get("decision").str().unwrap_or("").to_string();
    let ran = entries.iter().filter(|e| executed(e)).count();
    let asked: Vec<&&Value> = entries.iter().filter(|e| was_asked(e)).collect();
    let approved = asked.iter().filter(|e| executed(e)).count();
    let refused = entries.iter().filter(|e| decision(e) == "refused").count();
    let unanswered = entries.iter().filter(|e| decision(e) == "not approved").count();
    let errors = entries.iter().filter(|e| executed(e) && e.get("status").str() == Some("error")).count();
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
    let apart = entries.iter().filter(|e| executed(e) && is_job(e)).count();
    if apart > 0 {
        out += &trf!("{apart} of them ran apart from the console, each in a process of its own (corral run)\n",
                     "{apart} de ellas corrieron aparte de la consola, cada una en un proceso propio (corral run)\n");
    }
    out += &others_line(&others);
    out += &outside_lines(&outside);
    let changed = entries.iter().filter(|e| executed(e) && !change_lines(e).is_empty()).count();
    if changed > 0 {
        out += &trf!("{changed} changed the shape of data (rows, columns, new or removed): corral audit --changes\n",
                     "{changed} cambiaron la forma de los datos (filas, columnas, nuevos o eliminados): corral audit --changes\n");
    }
    let count = |elsewhere: bool| entries.iter().filter(|e| executed(e)).filter_map(|e| {
        let n = e.get("files").arr().iter().filter(|f| is_elsewhere(f) == elsewhere).count();
        let more = e.get(if elsewhere { "outside_more" } else { "files_more" }).num().unwrap_or(0.0) as usize;
        (n > 0).then_some(n + more)
    }).fold((0, 0), |(requests, all), n| (requests + 1, all + n));
    let (wrote, n) = count(false);
    if wrote > 0 {
        out += &trf!("{wrote} wrote, changed or removed files in the project ({n} files): corral audit --changes\n",
                     "{wrote} escribieron, cambiaron o borraron archivos del proyecto ({n} archivos): corral audit --changes\n");
    }
    let (wrote, n) = count(true);
    if wrote > 0 {
        out += &trf!("{wrote} wrote, changed or removed files outside the project ({n} files): corral audit --changes\n",
                     "{wrote} escribieron, cambiaron o borraron archivos de fuera del proyecto ({n} archivos): corral audit --changes\n");
    }
    let doubtful = entries.iter().filter(|e| executed(e) && !e.get("alongside").arr().is_empty()).count();
    if doubtful > 0 {
        out += &trf!("{doubtful} of them ran while something else ran too (another console's request or a job), so the same file can be in both\n",
                     "{doubtful} de ellas corrieron mientras también corría otra cosa (una petición de otra consola o un trabajo), así que un mismo archivo puede estar en las dos\n");
    }
    let foreign: Vec<&&Value> = entries.iter().filter(|e| executed(e) && code_from_outside(e).is_some()).collect();
    if !foreign.is_empty() {
        let first = foreign[0];
        let file = first.get("files").arr().iter().find(|f| !is_elsewhere(f) && matches!(f.get("change").str(), Some("new" | "changed")))
            .and_then(|f| f.get("path").str()).map(one_line).unwrap_or_default();
        let from = code_from_outside(first).unwrap_or_default();
        out += &trf!("! {} wrote the project's files with code that runs a script from outside it, such as {file} with {from}: the project's scripts may not make them again; corral audit --changes\n",
                     "! {} escribieron archivos del proyecto con código que corre un script de fuera de él, como {file} con {from}: puede que los scripts del proyecto no vuelvan a hacerlos; corral audit --changes\n", foreign.len());
    }
    let unlisted = entries.iter().filter(|e| executed(e) && e.get("files_unmeasured").str().is_some_and(|w| w != "partial")).count();
    if unlisted > 0 {
        out += &trf!("{unlisted} ran where the project's files couldn't be listed (too many, too slow to list, or unreadable): what they wrote isn't known\n",
                     "{unlisted} corrieron donde no se pudieron listar los archivos del proyecto (demasiados, lentos de listar, o ilegibles): no se sabe qué escribieron\n");
    }
    let partial = entries.iter().filter(|e| executed(e) && e.get("files_unmeasured").str() == Some("partial")).count();
    if partial > 0 {
        out += &trf!("{partial} ran where some of the project's folders couldn't be read: what they wrote there isn't known\n",
                     "{partial} corrieron donde algunas carpetas del proyecto no se pudieron leer: no se sabe qué escribieron ahí\n");
    }
    let (held, failed) = entries.iter().filter(|e| executed(e)).map(|e| check_counts(e)).fold((0, 0), |(a, b), (h, f)| (a + h, b + f));
    if held + failed > 0 {
        out += &trf!("Checks the session ran: {held} held, {failed} failed: corral audit --checks\n",
                     "Comprobaciones que corrió la sesión: {held} cumplidas, {failed} fallidas: corral audit --checks\n");
    }
    let warned = entries.iter().filter(|e| executed(e) && !e.get("warnings").arr().is_empty()).count();
    if warned > 0 {
        out += &trf!("{warned} gave warnings: corral audit --noted\n", "{warned} dieron advertencias: corral audit --noted\n");
    }
    let unseeded = entries.iter().filter(|e| executed(e) && e.get("random").str() == Some("unseeded")).count();
    if unseeded > 0 {
        out += &trf!("{unseeded} drew random numbers with no seed set in the session, so they won't come out the same again: corral audit --noted\n",
                     "{unseeded} usaron números aleatorios sin semilla fijada en la sesión, así que no saldrán igual otra vez: corral audit --noted\n");
    }
    let seen = packages(entries);
    if !seen.is_empty() {
        out += &trf!("Packages in use: {}\n", "Paquetes en uso: {}\n", seen.join(", "));
    }
    // The models fitted and the tests run, each with how many requests did it: how many
    // were tried for one question is part of judging what they found.
    let (mut fitted, mut tried): (usize, Vec<(String, usize)>) = (0, Vec::new());
    for e in entries.iter().filter(|e| executed(e)) {
        let names = models(e);
        fitted += usize::from(!names.is_empty());
        for n in names {
            match tried.iter_mut().find(|(m, _)| *m == n) {
                Some((_, k)) => *k += 1,
                None => tried.push((n, 1)),
            }
        }
    }
    if fitted > 0 {
        let list: Vec<String> = tried.iter().map(|(n, k)| if *k > 1 { format!("{n} ×{k}") } else { n.clone() }).collect();
        out += &trf!("{fitted} fitted a model or ran a statistical test ({}): corral audit --noted\n",
                     "{fitted} ajustaron un modelo o hicieron una prueba estadística ({}): corral audit --noted\n", list.join(", "));
    }
    // What you allowed, for the rest of the session or for the project, and what ran
    // because of it.
    let names = |e: &Value, field: &str| e.get(field).arr().iter().filter_map(|k| k.str().map(String::from)).collect::<Vec<_>>();
    // Only those that ran without asking: one that asked for another reason, or was
    // refused, didn't run because of the allowance.
    let by_allowance: Vec<&Value> = entries.iter().filter(|e| !was_asked(e) && decision(e) == "ran" && !e.get("allowed").arr().is_empty()).copied().collect();
    let mut given: Vec<String> = Vec::new();
    for (project, title) in [(false, tr("You allowed for the rest of the session", "Permitiste por el resto de la sesión")),
                             (true, tr("You allowed for the project", "Permitiste para el proyecto"))] {
        let these: Vec<&Value> = entries.iter().filter(|e| !e.get("granted").arr().is_empty() && (e.get("granted_for").str() == Some("project")) == project).copied().collect();
        if !these.is_empty() {
            out += &format!("\n{title}\n");
        }
        for e in these {
            let kinds = names(e, "granted");
            out += &format!("  {}  {}\n", time(e), crate::profile::allows_words(&kinds));
            given.extend(kinds);
        }
    }
    // Allowed before this period (yesterday, or in another session of the project), used in it.
    let mut earlier: Vec<String> = Vec::new();
    for g in by_allowance.iter().flat_map(|e| names(e, "allowed")) {
        if !given.contains(&g) && !earlier.contains(&g) {
            earlier.push(g);
        }
    }
    let by_allowance = by_allowance.len();
    if by_allowance > 0 && earlier.is_empty() {
        out += &trf!("  {by_allowance} request(s) ran without asking because of it\n",
                     "  {by_allowance} petición(es) corrieron sin preguntar por eso\n");
    } else if by_allowance > 0 {
        out += &trf!("\n{by_allowance} request(s) ran without asking because of what you allowed; from before: {}\n",
                     "\n{by_allowance} petición(es) corrieron sin preguntar por lo que permitiste; de antes: {}\n", crate::profile::allows_words(&earlier));
    }
    // Your decisions, the latest ones, each with why it asked and its code's first line.
    const SHOWN: usize = 12;
    if !asked.is_empty() {
        out += &format!("\n{}\n", tr("Your decisions", "Tus decisiones"));
        if asked.len() > SHOWN {
            out += &trf!("  … {} earlier ones: corral audit --last {}\n", "  … {} anteriores: corral audit --last {}\n",
                         asked.len() - SHOWN, logged);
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
    // What ran without asking but was noted: everyday steps worth a look afterwards.
    let quiet: Vec<&&Value> = entries.iter().filter(|e| !was_asked(e) && decision(e) == "ran" && !noted(e).is_empty()).collect();
    if !quiet.is_empty() {
        out += &format!("\n{}\n", tr("Noted, ran without asking", "Anotado, corrió sin preguntar"));
        if quiet.len() > SHOWN {
            out += &trf!("  … {} earlier ones: corral audit --noted\n", "  … {} anteriores: corral audit --noted\n", quiet.len() - SHOWN);
        }
        for e in quiet.iter().skip(quiet.len().saturating_sub(SHOWN)) {
            let what = crate::term::visible(&noted(e).join("; "), false).0;
            let what: String = if what.chars().count() > 100 { what.chars().take(99).collect::<String>() + "…" } else { what };
            out += &format!("  {}  {what}\n", time(e));
        }
        out += &format!("  {}\n", tr("With their code and the data's changes: corral audit --noted", "Con su código y los cambios en los datos: corral audit --noted"));
    }
    out += &format!("\n{}\n", tr("Every request, with its code: corral audit (--json for every field).",
                                 "Cada petición, con su código: corral audit (--json para todos los campos)."));
    out
}

/// The models a request fitted and the tests it ran, by their calls, each once: a script's
/// ("lm (analysis.R)") counted as its call.
fn models(e: &Value) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for n in e.get("models").arr().iter().filter_map(|n| n.str()) {
        let call = one_line(n.split(" (").next().unwrap_or(n));
        if !call.is_empty() && !out.contains(&call) {
            out.push(call);
        }
    }
    out
}

/// What the balanced profile noted in a request without asking.
fn noted(e: &Value) -> Vec<String> {
    e.get("noted").arr().iter().filter_map(|n| n.str().map(String::from)).collect()
}

    /// A request that outlived its corral eval counts once, as it ended and with what it
    /// A job's line goes in as it starts and its end in another: both read as one. In the
    /// script of what ran it is a comment, since its code didn't run in the session.
    #[test]
    fn a_job_is_one_request_and_a_comment_in_the_script() {
        let e = |s: &str| json::parse(s).unwrap();
        let all = joined(vec![
            e(r#"{"decision":"ran","lang":"r","code":"x <- 1","session":"s1","request":"0-z","status":"ok","time":"2026-12-16 11:59:00"}"#),
            e(r#"{"decision":"ran","lang":"r","code":"corral run maps.R 2026","job":true,"session":"s1","request":"1-a","status":"running","time":"2026-12-16 12:00:00"}"#),
            e(r#"{"decision":"ran","lang":"r","code":"a\nb","job":true,"session":"s1","request":"2-b","status":"running","time":"2026-12-16 12:01:00"}"#),
            e(r#"{"decision":"ended","lang":"r","job":true,"session":"s1","request":"1-a","status":"ok","exit":0,"files":[{"path":"map.png","change":"new","size":2}],"time":"2026-12-16 12:19:00"}"#),
        ]);
        assert_eq!(all.len(), 3);
        assert_eq!((all[1].get("status").str(), all[1].get("ended").str()), (Some("ok"), Some("2026-12-16 12:19:00")));
        assert!(open(&all[2]) && !open(&all[1]));
        let s = script_text(&all, "r", "today");
        let code: Vec<&str> = s.lines().filter(|l| !l.starts_with('#') && !l.is_empty()).collect();
        assert_eq!(code, ["x <- 1"], "{s}");
        assert!(s.contains("# corral run maps.R 2026\n") && s.contains("# a\n# b\n") && s.contains("map.png"), "{s}");
        let d = digest("t", &all.iter().collect::<Vec<_>>());
        assert!(d.contains(tr("2 of them ran apart", "2 de ellas corrieron aparte")), "{d}");
    }

    /// did; its end alone, without the request's own line, is nobody's.
    #[test]
    fn a_request_and_its_end_are_one() {
        let p = |en: &str, es: &str| if crate::i18n::es() { es.to_string() } else { en.to_string() };
        let e = |t: &str| json::parse(t).unwrap();
        let own = r#"{"decision":"ran","lang":"r","code":"slow()","session":"s1","request":"1-a","status":"timeout","output":"full","time":"2026-12-16 12:00:00","prev":"p1"}"#;
        let other = r#"{"decision":"ran","lang":"r","code":"x","session":"s2","request":"1-a","status":"timeout","time":"2026-12-16 12:00:01"}"#;
        let end = r#"{"decision":"ended","lang":"r","session":"s1","request":"1-a","status":"ok","output":"structure","files":[{"path":"t.csv","change":"new","size":2}],"alongside":["9-z"],"time":"2026-12-16 12:19:00","prev":"p2"}"#;
        let all = joined(vec![e(own), e(other), e(end)]);
        assert_eq!(all.len(), 2);
        let one = &all[0];
        let get = |k: &str| one.get(k).str().unwrap_or("").to_string();
        assert_eq!([get("decision"), get("code"), get("status"), get("output"), get("time"), get("ended"), get("prev")],
                   ["ran", "slow()", "ok", "structure", "2026-12-16 12:00:00", "2026-12-16 12:19:00", "p1"]);
        assert!(in_script(one) && !in_script(&all[1]));
        let files = file_lines(one).join("\n");
        assert!(files.contains("t.csv") && files.contains(&p("may have written some of these", "puede haber escrito algunos de estos")), "{files}");
        let text = digest("t", &all.iter().collect::<Vec<_>>());
        assert!(text.contains(&p("2 requests", "2 peticiones")) && text.contains(&p("1 of them ran while something else ran too", "1 de ellas corrieron mientras también corría otra cosa")), "{text}");

        assert!(is_end(&joined(vec![e(end)])[0]));
        // The lines shown can start after the request's own.
        let lines = [own, other, end];
        assert_eq!(shown_entries(&lines, &lines[2..]).iter().map(|e| e.get("code").str().unwrap_or("").to_string()).collect::<Vec<_>>(), ["slow()"]);
        assert_eq!(shown_entries(&lines, &lines[1..2]).len(), 1);
    }

#[cfg(test)]
mod tests {
    #[test]
    fn a_long_answer_keeps_its_start_and_the_status_after_it() {
        let read = |bytes: Vec<u8>| super::kept_first(Some(std::io::Cursor::new(bytes))).recv().unwrap();
        assert_eq!(read(b"{}\n200".to_vec()), "{}\n200");
        let padded = [b"{}".to_vec(), vec![b' '; 70_000], b"\n200".to_vec()].concat();
        let kept = read(padded);
        assert!(kept.len() <= 64 * 1024 + 8 && kept.ends_with("\n200"), "{}", kept.len());
        assert_eq!(crate::otlp::refused(&kept), None, "a 200 is a 200 however long the answer");
        let page = [b"<html>".to_vec(), vec![b'x'; 200_000], b"</html>\n200".to_vec()].concat();
        let kept = read(page);
        assert!(kept.len() <= 64 * 1024 + 8 && kept.ends_with("x\n200"), "only the status after the cut: {}", kept.len());
        assert!(crate::otlp::refused(&kept).is_some());
        // A newline right after the cut, then one long line: the tail stays bounded.
        let long_last = [vec![b'{'; 64 * 1024], b"\n".to_vec(), vec![b'y'; 300_000]].concat();
        let kept = read(long_last);
        assert!(kept.len() <= 64 * 1024 + 64, "{}", kept.len());
    }

    use super::*;

    #[test]
    fn a_line_s_project_names_its_folder() {
        let home = Path::new("/home/ana");
        assert_eq!(project_folder("~", home), PathBuf::from("/home/ana"), "the home folder itself");
        assert_eq!(project_folder("~/proj/a", home), PathBuf::from("/home/ana/proj/a"));
        assert_eq!(project_folder("/srv/data", home), PathBuf::from("/srv/data"));
        assert_eq!(project_folder("~ana/x", home), PathBuf::from("~ana/x"), "not ~ followed by a name");
    }

    /// A line's project: your home folder as ~, a folder in it as ~/…, any other as its
    /// real path, and a home folder's name inside another path left as it is.
    #[test]
    fn a_project_is_named_from_your_home_folder() {
        let home = std::fs::canonicalize(env::home()).unwrap_or_else(|_| env::home());
        assert_eq!(project_of(&home), "~");
        assert_eq!(project_of(&home.join("no such folder/survey")), "~/no such folder/survey");
        let other = Path::new("/no-such-root").join(home.strip_prefix("/").unwrap_or(&home));
        assert_eq!(project_of(&other), other.display().to_string());
    }

    /// A file outside the project shows by its whole path, is counted apart from the
    /// project's, and isn't one of the files a script from outside made in it; the places
    /// that couldn't be read in time are said.
    #[test]
    fn files_outside_the_project_are_told_from_its_own() {
        let p = |en: &str, es: &str| if crate::i18n::es() { es.to_string() } else { en.to_string() };
        let shared = env::home().join("shared/fig.png").display().to_string();
        let file = |path: &str| crate::json::obj(vec![("path", path.into()), ("change", "changed".into()), ("size", 2048.0.into())]);
        let entry = |files: Vec<Value>| crate::json::obj(vec![("decision", "ran".into()), ("lang", "r".into()), ("code", "x".into()), ("status", "ok".into()),
            ("time", "2026-12-01 10:00:00".into()), ("code_outside", Value::Arr(vec!["/tmp/a.R".into()])), ("files", Value::Arr(files)), ("outside_unread", 2.0.into())]);
        let out = entry(vec![file(&shared)]);
        assert_eq!(file_lines(&out), [p("~/shared/fig.png: changed, 2 KB", "~/shared/fig.png: cambió, 2 KB")]);
        assert!(fact_lines(&out).iter().any(|l| l.starts_with(&p("2 folder(s) outside the project", "2 carpeta(s) de fuera del proyecto"))));
        let mut both = entry(vec![file("out/t.csv"), file(&shared)]);
        both.set("outside_more", 3.0.into());
        assert!(file_lines(&both).contains(&p("and 3 more files", "y 3 archivos más")), "{:?}", file_lines(&both));
        let d = digest("t", &[&out, &both]);
        assert!(d.contains(&p("1 wrote, changed or removed files in the project (1 files)", "1 escribieron, cambiaron o borraron archivos del proyecto (1 archivos)")), "{d}");
        assert!(d.contains(&p("2 wrote, changed or removed files outside the project (5 files)", "2 escribieron, cambiaron o borraron archivos de fuera del proyecto (5 archivos)")), "{d}");
        assert!(d.contains(&p("! 1 wrote the project's files", "! 1 escribieron archivos del proyecto")) && d.contains("out/t.csv"), "{d}");
    }

    /// What the balanced profile noted without asking shows under its request in the
    /// script, and in the summary's own list.
    #[test]
    fn noted_steps_show_in_the_script_and_the_summary() {
        let p = |en: &str, es: &str| if crate::i18n::es() { es.to_string() } else { en.to_string() };
        let e = json::parse(r#"{"decision":"ran","access":"balanced","risk":[],"noted":["writes files: ggsave"],"lang":"r","agent_pane":"w1:p2","code":"ggsave('p.png')","status":"ok","time":"2026-12-01 10:00:00"}"#).unwrap();
        let t = script_text(std::slice::from_ref(&e), "r", "in this session (~/proj)");
        assert!(t.contains(&p("ran without asking; noted: writes files: ggsave", "corrió sin preguntar; anotado: writes files: ggsave")), "{t}");
        let d = digest("t", &[&e]);
        assert!(d.contains(&p("Noted, ran without asking", "Anotado, corrió sin preguntar")) && d.contains("10:00  writes files: ggsave"), "{d}");
        assert!(d.contains("corral audit --noted"), "{d}");
        // --noted: each request that ran unasked with something noted, with the data's
        // changes and its code's first line; one you approved, or one with nothing noted, isn't listed.
        let changed = json::parse(r#"{"decision":"ran","access":"balanced","risk":[],"noted":["drops, invents or samples data, which can bias the analysis: na.omit"],"changes":[{"name":"d","before":[10,2],"after":[8,2]}],"lang":"r","agent_pane":"w1:p2","code":"d <- na.omit(d)\nnrow(d)","status":"ok","time":"2026-12-01 10:05:00"}"#).unwrap();
        let asked = json::parse(r#"{"decision":"ran","access":"balanced","risk":["deletes files: unlink"],"noted":["writes files: write.csv"],"asked":true,"why":["deletes files: unlink"],"lang":"r","code":"unlink('a'); write.csv(d, 'b.csv')","status":"ok","time":"2026-12-01 10:06:00"}"#).unwrap();
        let plain = json::parse(r#"{"decision":"ran","access":"balanced","risk":[],"lang":"r","code":"summary(d)","status":"ok","time":"2026-12-01 10:07:00"}"#).unwrap();
        let n = noted_report("t", &[&e, &changed, &asked, &plain], true);
        assert!(n.contains("10:00:00 · ") && n.contains("  writes files: ggsave\n") && n.contains("  › ggsave('p.png')\n"), "{n}");
        assert!(n.contains("  drops, invents or samples data, which can bias the analysis: na.omit\n") && n.contains("› d <- na.omit(d) …"), "{n}");
        assert!(n.contains(&p("d: 10 → 8 rows (-2)", "d: 10 → 8 filas (-2)")), "{n}");
        assert!(!n.contains("unlink") && !n.contains("summary(d)"), "{n}");
        assert!(n.contains(&p("2 of 3 requests that ran without asking had something noted", "2 de 3 peticiones que corrieron sin preguntar")), "{n}");
        assert!(noted_report("t", &[&plain], true).contains(&p("Nothing was noted for them.", "No se anotó nada para ellas.")));
    }

    /// A project listed only in part says so, with how many folders couldn't be read; the
    /// summary counts those requests apart from the ones whose files weren't listed at all.
    #[test]
    fn a_partial_listing_says_so() {
        let p = |en: &str, es: &str| if crate::i18n::es() { es.to_string() } else { en.to_string() };
        let e = json::parse(r#"{"decision":"ran","lang":"r","code":"x","status":"ok","time":"2026-12-01 10:00:00","files_unmeasured":"partial","folders_unread":2,
            "folder":"/p","files":[{"path":"out.csv","change":"new","size":3}]}"#).unwrap();
        assert_eq!(fact_lines(&e), [p("the project's files were listed only in part: 2 folder(s) couldn't be read, and what changed in them isn't known",
                                      "los archivos del proyecto se listaron solo en parte: 2 carpeta(s) no se pudieron leer, y no se sabe qué cambió en ellas")]);
        assert_eq!(file_lines(&e), [p("out.csv: new, 3 B", "out.csv: nuevo, 3 B")]);
        let d = digest("t", &[&e]);
        assert!(d.contains(&p("1 ran where some of the project's folders couldn't be read", "1 corrieron donde algunas carpetas del proyecto no se pudieron leer")), "{d}");
        assert!(!d.contains(&p("couldn't be listed", "no se pudieron listar")), "{d}");
        let unlisted = json::parse(r#"{"decision":"ran","lang":"r","code":"x","status":"ok","time":"2026-12-01 10:00:00","files_unmeasured":"too many files"}"#).unwrap();
        let d = digest("t", &[&unlisted]);
        assert!(d.contains(&p("1 ran where the project's files couldn't be listed", "1 corrieron donde no se pudieron listar")) && !d.contains("folders"), "{d}");
        // Too slow to list (a Windows drive under WSL): not listed, and it says why.
        let slow = json::parse(r#"{"decision":"ran","lang":"r","code":"x","status":"ok","time":"2026-12-01 10:00:00","files_unmeasured":"slow"}"#).unwrap();
        assert_eq!(fact_lines(&slow), [p("the project's files weren't listed: listing them took longer than 50 ms",
                                         "los archivos del proyecto no se listaron: listarlos tardaba más de 50 ms")]);
        assert!(digest("t", &[&slow]).contains(&p("1 ran where the project's files couldn't be listed (too many, too slow to list, or unreadable)",
                                                  "1 corrieron donde no se pudieron listar los archivos del proyecto (demasiados, lentos de listar, o ilegibles)")));
    }

    /// Checks read as one line each, held or failed with what it said; the agent hears how
    /// many held and each that failed; --noted shows the failed ones, the script both.
    #[test]
    fn checks_read_as_held_or_failed() {
        let p = |en: &str, es: &str| if crate::i18n::es() { es.to_string() } else { en.to_string() };
        let e = json::parse(r#"{"decision":"ran","status":"error","lang":"r","code":"x","time":"2026-12-08 10:00:00","checks":[
            {"check":"three rows","ok":true},
            {"check":"x > 0","ok":false,"why":"x > 0 is not TRUE"},
            {"check":"one row per patient","ok":false,"why":"one row per patient"}]}"#).unwrap();
        assert_eq!(check_lines(&e), [p("check held: three rows", "comprobación cumplida: three rows"),
                                     p("check failed: x > 0 (x > 0 is not TRUE)", "comprobación fallida: x > 0 (x > 0 is not TRUE)"),
                                     p("check failed: one row per patient", "comprobación fallida: one row per patient")]);
        let agent = checks_for_agent(&e, false);
        assert_eq!(agent.len(), 3);
        assert!(agent[0].contains(&p("1 held, 2 failed", "1 cumplidas, 2 fallidas")), "{agent:?}");
        // With restricted output, the failed ones by their label only: what R said can be values.
        let kept = checks_for_agent(&e, true);
        assert_eq!(kept.len(), 3);
        assert!(kept.iter().all(|l| !l.contains("is not TRUE")) && kept[1].ends_with("x > 0"), "{kept:?}");
        assert!(fact_lines(&e).iter().all(|l| !l.contains("three rows")) && fact_lines(&e).len() == 2);
        assert_eq!(measured_lines(&e).len(), 3);
        assert!(checks_for_agent(&json::parse(r#"{"code":"x"}"#).unwrap(), false).is_empty());
        let d = digest("t", &[&e]);
        assert!(d.contains(&p("Checks the session ran: 1 held, 2 failed: corral audit --checks",
                              "Comprobaciones que corrió la sesión: 1 cumplidas, 2 fallidas: corral audit --checks")), "{d}");
    }

    /// Past the first 100, the checks are counted: the totals and the reports include them.
    #[test]
    fn checks_past_the_first_hundred_are_counted() {
        let p = |en: &str, es: &str| if crate::i18n::es() { es.to_string() } else { en.to_string() };
        let e = json::parse(r#"{"checks":[{"check":"a","ok":true},{"check":"b","ok":false}],"checks_more":{"held":149,"failed":0}}"#).unwrap();
        assert_eq!(check_counts(&e), (150, 1));
        assert_eq!(check_lines(&e).last().unwrap(), &p("and 149 more not listed (149 held, 0 failed)", "y 149 más sin listar (149 cumplidas, 0 fallidas)"));
        assert!(checks_for_agent(&e, false)[0].contains(&p("150 held, 1 failed", "150 cumplidas, 1 fallidas")));
    }

    /// What a request kept from the agent stays kept when the agent reads the audit: the
    /// checks' messages and the warnings' text go, their labels and counts stay.
    #[test]
    fn restricted_entries_keep_their_values_from_the_agent() {
        let e = |output: &str, shared: &str| json::parse(&format!(r#"{{"output":"{output}"{shared},"warnings":["mean is 52817"],
            "checks":[{{"check":"x > 0","ok":false,"why":"total is 61000"}}]}}"#)).unwrap();
        assert!(values_kept(&e("structure", "")) && values_kept(&e("review", r#","shared":false"#)));
        assert!(!values_kept(&e("full", "")) && !values_kept(&e("review", r#","shared":true"#)));
        let read = for_agent(e("structure", "")).to_json();
        assert!(!read.contains("52817") && !read.contains("61000") && read.contains("x > 0") && read.contains("\"warnings_not_shown\":1"), "{read}");
    }

    /// A rerun from scratch, an approval of results, a second agent's review (of a script or
    /// of a turn) and a change to a setting are counted apart: not as requests, nor as
    /// requests that didn't run.
    #[test]
    fn the_summary_counts_verify_approve_and_review_apart() {
        let p = |en: &str, es: &str| if crate::i18n::es() { es.to_string() } else { en.to_string() };
        let e = |s: &str| json::parse(s).unwrap();
        let ran = e(r#"{"decision":"ran","access":"balanced","lang":"r","code":"x","status":"ok","time":"2026-12-09 21:50:00"}"#);
        let verify = e(r#"{"decision":"allowed","lang":"verify","code":"x","verified":"unverified","time":"2026-12-09 00:04:45"}"#);
        let unanswered = e(r#"{"decision":"not approved","lang":"verify","code":"x","time":"2026-12-09 00:05:00"}"#);
        let approve = e(r#"{"decision":"approved","lang":"approve","time":"2026-12-09 00:24:43"}"#);
        let review = e(r#"{"decision":"reviewed","lang":"review","outcome":"concerns","time":"2026-12-09 11:28:23"}"#);
        let turn = e(r#"{"decision":"reviewed","lang":"turn","outcome":"no concerns","agent_pane":"w1:p2","time":"2026-12-09 21:51:00"}"#);
        let kept = e(r#"{"decision":"kept","lang":"decide","code":"adults are 18 and over","agent_pane":"w1:p2","time":"2026-12-09 21:52:00"}"#);
        let d = digest("t", &[&verify, &unanswered, &approve, &review, &ran, &turn, &kept]);
        assert!(d.contains(&p("1 decisions of yours to keep in the project", "1 decisiones tuyas para guardar en el proyecto")), "{d}");
        assert!(d.contains(&p("1 requests, at 21:50: 1 ran without asking, 0 approved by you\n",
                              "1 peticiones, a las 21:50: 1 sin preguntar, 0 aprobadas por ti\n")), "{d}");
        assert!(d.contains(&p("Besides: 2 requests to rerun a script from scratch (corral verify), 1 approvals of results to go out (corral approve), 1 reviews by a second agent (corral review), 1 reviews of an agent's turn",
                              "Además: 2 pedidos de volver a correr un script desde cero (corral verify), 1 aprobaciones de resultados para salir (corral approve), 1 revisiones de un segundo agente (corral review), 1 revisiones del turno de un agente")), "{d}");
        assert!(!d.contains(&p("didn't run", "no corrieron")) && !d.contains(&p("Your decisions", "Tus decisiones")), "{d}");
        // Concerns an earlier review raised that came up again, still open, are counted.
        let again = e(r#"{"decision":"reviewed","lang":"turn","outcome":"concerns","repeats":2,"settled":1,"time":"2026-12-09 22:10:00"}"#);
        let d = digest("t", &[&turn, &again]);
        assert!(d.contains(&p("2 reviews of an agent's turn (2 concerns raised before, still open)",
                              "2 revisiones del turno de un agente (2 reparos planteados antes, aún abiertos)")), "{d}");
        // The hint to earlier decisions counts every entry, as `corral audit --last` does.
        let refused = e(r#"{"decision":"refused","access":"ask","lang":"r","code":"x","time":"2026-12-09 21:00:00"}"#);
        let mut all: Vec<&Value> = std::iter::repeat_n(&refused, 13).collect();
        all.extend(std::iter::repeat_n(&review, 13));
        let d = digest("t", &all);
        assert!(d.contains("corral audit --last 26"), "{d}");
        // Without requests, they still show.
        let d = digest("t", &[&verify]);
        assert!(d.contains(&p("No agent requests.", "No hay peticiones de agentes.")) && d.contains("corral verify"), "{d}");
    }

    /// Files a request wrote with a script from outside the project are marked: in the
    /// lines that list them (for the agent, --changes and the script) and in the summary. A
    /// script outside that wrote nothing isn't.
    #[test]
    fn files_written_by_code_from_outside_the_project_are_marked() {
        let p = |en: &str, es: &str| if crate::i18n::es() { es.to_string() } else { en.to_string() };
        let e = |s: &str| json::parse(s).unwrap();
        let wrote = e(r#"{"decision":"ran","lang":"r","code":"source('/tmp/a/table.R')","status":"ok","time":"2026-12-10 10:00:00",
            "code_outside":["/tmp/a/table.R"],"files":[{"path":"results/t.xlsx","change":"new","size":2048}]}"#);
        let lines = file_lines(&wrote);
        assert_eq!(lines[1], p("its code runs a script from outside the project (/tmp/a/table.R): the project's scripts may not make these files again",
                               "su código corre un script de fuera del proyecto (/tmp/a/table.R): puede que los scripts del proyecto no vuelvan a hacer estos archivos"));
        let nothing = e(r#"{"decision":"ran","lang":"r","code":"source('/tmp/a/look.R')","status":"ok","time":"2026-12-10 10:01:00","code_outside":["/tmp/a/look.R"]}"#);
        assert!(file_lines(&nothing).is_empty());
        let d = digest("t", &[&wrote, &nothing]);
        assert!(d.contains(&p("! 1 wrote the project's files with code that runs a script from outside it, such as results/t.xlsx with /tmp/a/table.R: the project's scripts may not make them again; corral audit --changes",
                              "! 1 escribieron archivos del proyecto con código que corre un script de fuera de él, como results/t.xlsx con /tmp/a/table.R: puede que los scripts del proyecto no vuelvan a hacerlos; corral audit --changes")), "{d}");
    }

    /// What agents did outside Corral is counted apart from their requests: the commands that
    /// ran R or Python, the data files opened (each once), and in a sensitive project a mark.
    #[test]
    fn the_summary_says_what_agents_did_outside_corral() {
        let p = |en: &str, es: &str| if crate::i18n::es() { es.to_string() } else { en.to_string() };
        let e = |s: &str| json::parse(s).unwrap();
        let ran = e(r#"{"decision":"ran","access":"balanced","lang":"r","code":"x","status":"ok","time":"2026-12-09 21:50:00"}"#);
        let script = e(r#"{"decision":"outside","lang":"shell","agent_pane":"w1:p2","call":"t1","code":"Rscript analysis.R","runs":["Rscript"],"time":"2026-12-09 21:51:00"}"#);
        let peek = e(r#"{"decision":"outside","lang":"shell","agent_pane":"w1:p2","call":"t2","code":"head -5 data/p.csv","reads":["data/p.csv"],"time":"2026-12-09 21:52:00"}"#);
        let read = e(r#"{"decision":"outside","lang":"read","agent_pane":"w1:p2","call":"t3","code":"data/p.csv","reads":["data/p.csv"],"time":"2026-12-09 21:53:00"}"#);
        let d = digest("t", &[&ran, &script, &peek, &read]);
        assert!(d.contains(&p("1 requests, at 21:50: 1 ran without asking", "1 peticiones, a las 21:50: 1 sin preguntar")), "{d}");
        assert!(d.contains(&p("Outside Corral: 1 commands of the agents' ran R, Python, DuckDB or a SQL client in their own shell (Rscript analysis.R)",
                              "Fuera de Corral: 1 comandos de los agentes corrieron R, Python, DuckDB o un cliente SQL en su propia shell (Rscript analysis.R)")), "{d}");
        assert!(d.contains(&p("Outside Corral: 1 data files the agents opened themselves (data/p.csv)",
                              "Fuera de Corral: 1 archivos de datos que los agentes abrieron por su cuenta (data/p.csv)")), "{d}");
        assert!(!d.contains("! ") && !d.contains(&p("didn't run", "no corrieron")), "{d}");
        let sensitive = e(r#"{"decision":"outside","lang":"read","agent_pane":"w1:p2","call":"t4","code":"data/q.csv","reads":["data/q.csv"],"sensitive":true,"time":"2026-12-09 21:54:00"}"#);
        let d = digest("t", &[&sensitive]);
        assert!(d.contains(&p("No agent requests.", "No hay peticiones de agentes.")) && d.contains("(data/q.csv)")
                && d.contains(&p("! In a sensitive project", "! En un proyecto sensible")), "{d}");
        let unread = e(r#"{"decision":"outside","lang":"shell","agent_pane":"w1:p2","unread":40,"code":"40 tool calls not read","time":"2026-12-09 21:55:00"}"#);
        let d = digest("t", &[&unread]);
        assert!(d.contains(&p("Outside Corral: 40 tool calls of the agents' weren't read, too many in one turn",
                              "Fuera de Corral: 40 llamadas de los agentes no se leyeron, demasiadas en un turno")), "{d}");
        // A data file it only wrote, in a sensitive project, didn't reach the model.
        let wrote = e(r#"{"decision":"outside","lang":"write","agent_pane":"w1:p2","call":"t5","code":"data/r.csv","writes":["data/r.csv"],"sensitive":true,"time":"2026-12-09 21:56:00"}"#);
        let d = digest("t", &[&wrote, &peek]);
        assert!(d.contains(&p("Outside Corral: 1 data files the agents wrote or deleted themselves (data/r.csv)",
                              "Fuera de Corral: 1 archivos de datos que los agentes escribieron o borraron por su cuenta (data/r.csv)"))
                && !d.contains("! "), "{d}");
    }

    /// A script file an agent ran outside Corral is a comment where it ran, with what ran
    /// it and its copy, or why there is none; the lines of what ran outside aren't counted
    /// as requests that didn't run.
    #[test]
    fn scripts_run_outside_are_comments_in_the_script() {
        let p = |en: &str, es: &str| if crate::i18n::es() { es.to_string() } else { en.to_string() };
        let e = |s: &str| json::parse(s).unwrap();
        let ran = e(r#"{"decision":"ran","lang":"r","code":"x <- 1","status":"ok","time":"2026-12-09 21:50:00"}"#);
        let both = e(r#"{"decision":"outside","lang":"shell","agent_pane":"w1:p2","call":"t1","code":"Rscript a.R; python b.py","runs":["Rscript","python"],
                       "scripts":[{"path":"a.R","sha256":"aa","bytes":10,"with":"Rscript"},{"path":"b.py","sha256":"bb","bytes":10,"with":"python"}],"time":"2026-12-09 21:51:00"}"#);
        let unwritten = e(r#"{"decision":"outside","lang":"shell","agent_pane":"w1:p2","call":"t2","code":"Rscript c.R","runs":["Rscript"],
                            "scripts":[{"path":"c.R","sha256":"cc","bytes":20,"kept":false}],"time":"2026-12-09 21:52:00"}"#);
        let large = e(r#"{"decision":"outside","lang":"shell","agent_pane":"w1:p2","call":"t3","code":"Rscript d.R","runs":["Rscript"],
                        "scripts":[{"path":"d.R","sha256":"dd","bytes":2000000,"kept":false}],"time":"2026-12-09 21:53:00"}"#);
        let text = script_text(&[ran.clone(), both.clone(), unwritten, large], "r", "here");
        assert!(!text.contains(&p("refused or not run", "rechazadas o que no corrieron")), "{text}");
        assert!(text.contains(&p("outside Corral, in a process of its own: Rscript a.R", "fuera de Corral, en un proceso propio: Rscript a.R")), "{text}");
        assert!(text.contains(&p("Its copy is no longer kept (audit_days); its SHA-256: aa", "Su copia ya no se guarda (audit_days); su SHA-256: aa")), "{text}");
        assert!(text.contains(&p("No copy kept: it couldn't be written; its SHA-256: cc", "Sin copia: no se pudo escribir; su SHA-256: cc")), "{text}");
        assert!(text.contains(&p("No copy kept (larger than 1 MB); its SHA-256: dd", "Sin copia (pesa más de 1 MB); su SHA-256: dd")), "{text}");
        let text = script_text(&[ran, both], "python", "here");
        assert!(text.contains(&p("outside Corral, in a process of its own: python b.py", "fuera de Corral, en un proceso propio: python b.py"))
                && !text.contains("Rscript b.py"), "{text}");
    }

    /// A log's links: each line names the SHA-256 of the one before it; the first, the last
    /// line a cut removed or, with no cut, nothing; and the last is the one Corral noted.
    #[test]
    fn links_show_a_line_changed_removed_or_added() {
        let p = |en: &str, es: &str| if crate::i18n::es() { es.to_string() } else { en.to_string() };
        let sha = |l: &str| crate::sha256::sha256_hex(l.as_bytes());
        let chain = |from: &str, n: usize| {
            let mut prev = from.to_string();
            (0..n).map(|i| {
                let l = format!(r#"{{"decision":"ran","code":"x <- {i}","time":"2026-12-13 10:00:0{i}","prev":"{prev}"}}"#);
                prev = sha(&l);
                l
            }).collect::<Vec<_>>()
        };
        let log = |lines: &[String]| lines.iter().map(|l| format!("{l}\n")).collect::<String>().into_bytes();
        let last = |l: &str| json::parse(&format!(r#"{{"sha256":"{}","time":"t"}}"#, sha(l))).unwrap();
        let none = Value::Null;
        let lines = chain(&sha(""), 4);
        let whole = links_in(&log(&lines), &none, &last(&lines[3]));
        assert!(whole.breaks.is_empty() && whole.lines == 4 && whole.unlinked == 0, "{:?}", whole.breaks);
        assert_eq!(whole.since.as_deref(), Some("2026-12-13 10:00:00"));

        // A line changed: the one after it says so, naming it.
        let mut changed = lines.clone();
        changed[1] = changed[1].replace("x <- 1", "x <- 9");
        let l = links_in(&log(&changed), &none, &last(&lines[3]));
        assert_eq!(l.breaks, [p("line 3 (2026-12-13 10:00:02): it was written after another line than line 2: line 2 was changed, or lines between them were removed or added",
                                "línea 3 (2026-12-13 10:00:02): se escribió después de otra línea que la 2: la línea 2 cambió, o se quitaron o agregaron líneas entre ambas")]);
        // One removed in the middle; one removed at the end; one added at the end.
        let middle = [lines[0].clone(), lines[2].clone(), lines[3].clone()];
        assert_eq!(links_in(&log(&middle), &none, &last(&lines[3])).breaks.len(), 1);
        let end = links_in(&log(&lines[..3]), &none, &last(&lines[3]));
        assert_eq!(end.breaks, [p("the end: the last line Corral wrote, at t, isn't there: lines were removed from the end, or the log was put back from a copy",
                                  "el final: la última línea que escribió Corral, a las t, no está: se quitaron líneas del final, o el registro se reemplazó por una copia")]);
        let mut added = lines.clone();
        added.push(r#"{"decision":"ran","code":"y","time":"2026-12-13 10:00:09"}"#.into());
        let l = links_in(&log(&added), &none, &last(&lines[3]));
        assert_eq!(l.breaks.len(), 2, "{:?}", l.breaks);
        assert!(l.breaks[0].starts_with(&p("line 5 (2026-12-13 10:00:09): it names no line before it", "línea 5 (2026-12-13 10:00:09): no nombra una línea anterior")), "{:?}", l.breaks);
        assert!(l.breaks[1].starts_with(&p("the end: 1 lines come after", "el final: 1 líneas vienen después")), "{:?}", l.breaks);

        // The start: after a cut, the first line names the last one it removed; lines
        // removed some other way show, with or without a cut.
        let cut_lines = chain(&sha("old"), 3);
        let cut = json::parse(&format!(r#"{{"sha256":"{}","time":"2026-12-12 09:00:00","lines":5}}"#, sha("old"))).unwrap();
        let l = links_in(&log(&cut_lines), &cut, &last(&cut_lines[2]));
        assert!(l.breaks.is_empty() && l.after_cut == Some(("2026-12-12 09:00:00".into(), 5)), "{:?}", l.breaks);
        let l = links_in(&log(&cut_lines[1..]), &cut, &last(&cut_lines[2]));
        assert!(l.breaks.len() == 1 && l.breaks[0].contains("2026-12-12 09:00:00"), "{:?}", l.breaks);
        assert!(links_in(&log(&lines[1..]), &none, &last(&lines[3])).breaks[0].contains(&p("no cut of old lines", "ningún recorte")));
        // Every line cut: the last one Corral wrote is the last one cut.
        assert!(links_in(b"", &cut, &json::parse(&format!(r#"{{"sha256":"{}"}}"#, sha("old"))).unwrap()).breaks.is_empty());

        // Lines from before the links count apart, and the first linked one names the last of them.
        let old = r#"{"decision":"ran","code":"z","time":"2026-12-01 10:00:00"}"#.to_string();
        let mut mixed = vec![old.clone()];
        mixed.extend(chain(&sha(&old), 2));
        let l = links_in(&log(&mixed), &none, &last(&mixed[2]));
        assert!(l.breaks.is_empty() && l.unlinked == 1, "{:?}", l.breaks);
        // A line cut short (a full disk): it is said once, and the next one names the line
        // Corral wrote before it.
        let mut short = lines[..2].to_vec();
        short.push(r#"{"decision":"ran","ti"#.into());
        short.extend(chain(&sha(&lines[1]), 1));
        let l = links_in(&log(&short), &none, &last(&short[3]));
        assert_eq!(l.breaks, [p("line 3: it isn't a whole line Corral wrote: cut short, or changed", "línea 3: no es una línea completa escrita por Corral: cortada, o cambiada")]);
        // Linked lines, and no note of the last one written: the end can't be checked.
        let l = links_in(&log(&lines), &none, &none);
        assert!(l.breaks.len() == 1 && l.breaks[0].contains("audit-last.json"), "{:?}", l.breaks);
    }

    /// The last line's SHA-256, read from the end: one longer than the first step, and one
    /// a write cut short.
    #[test]
    fn the_last_line_is_read_from_the_end() {
        let dir = crate::testdir::Gone::empty(std::env::temp_dir().join(format!("corral-last-line-{}", std::process::id())));
        let path = dir.0.join("audit.jsonl");
        let long = "x".repeat(40 << 10);
        std::fs::write(&path, format!("first\n{long}\n")).unwrap();
        assert_eq!(last_line_sha(&path), Some((crate::sha256::sha256_hex(long.as_bytes()), true)));
        std::fs::write(&path, "first\n{\"cut").unwrap();
        assert_eq!(last_line_sha(&path), Some((crate::sha256::sha256_hex(b"{\"cut"), false)));
        std::fs::write(&path, "").unwrap();
        assert_eq!(last_line_sha(&path), None);
        assert_eq!(last_line_sha(&dir.0.join("none")), None);
    }

    /// The summary counts the requests that fitted a model or ran a test, and names each
    /// call with how many requests made it; a script's are counted as its call.
    #[test]
    fn the_summary_counts_models_and_tests() {
        let p = |en: &str, es: &str| if crate::i18n::es() { es.to_string() } else { en.to_string() };
        let entry = |models: &str, decision: &str| json::parse(&format!(
            r#"{{"decision":"{decision}","access":"balanced","risk":[],"models":{models},"lang":"r","code":"x","status":"ok","time":"2026-12-01 10:00:00"}}"#)).unwrap();
        let (a, b, c, refused) = (entry(r#"["lm","t.test"]"#, "ran"), entry(r#"["lm (analysis.R)"]"#, "ran"), entry(r#"["glm"]"#, "ran"),
                                  entry(r#"["lm"]"#, "refused"));
        let d = digest("t", &[&a, &b, &c, &refused]);
        assert!(d.contains(&p("3 fitted a model or ran a statistical test (lm ×2, t.test, glm): corral audit --noted",
                              "3 ajustaron un modelo o hicieron una prueba estadística (lm ×2, t.test, glm): corral audit --noted")), "{d}");
        let none = entry("[]", "ran");
        assert!(!digest("t", &[&none]).contains(&p("fitted a model", "ajustaron un modelo")));
    }

    /// Right after a request, the agent hears only the changes to tables that were there
    /// before: not a new one, nor one replaced in the same shape.
    #[test]
    fn the_agent_hears_only_changes_to_tables_from_before() {
        let changes = json::parse(r#"[
            {"name":"sales","before":[10000,8],"after":[9412,8]},
            {"name":"wide","before":[100,8],"after":[100,9]},
            {"name":"fit_data","before":null,"after":[12,4]},
            {"name":"tmp","before":[500,3],"after":null},
            {"name":"same","before":[3,3],"after":[3,3]}]"#).unwrap();
        let p = |en: &str, es: &str| if crate::i18n::es() { es.to_string() } else { en.to_string() };
        assert_eq!(changes_for_agent(&changes), [
            p("sales: 10,000 → 9,412 rows (-588)", "sales: 10.000 → 9.412 filas (-588)"),
            p("wide: 8 → 9 columns (+1)", "wide: 8 → 9 columnas (+1)"),
            p("tmp: removed (it was 500 × 3)", "tmp: eliminado (era 500 × 3)"),
        ]);
    }

    /// What a request changed in the data reads as one line per object: rows and columns
    /// before and after with the difference, new, removed, or replaced in the same shape;
    /// and the script shows those lines as comments under the request, never as code.
    #[test]
    fn data_changes_read_as_one_line_each() {
        let p = |en: &str, es: &str| if crate::i18n::es() { es.to_string() } else { en.to_string() };
        let e = json::parse(r#"{"time":"2026-12-01 10:42:13","decision":"ran","lang":"r","agent_pane":"w1:p3","code":"sales <- sales[sales$amount > 0, ]","changes":[
            {"name":"sales","before":[10000,8],"after":[9412,8]},
            {"name":"wide","before":[100,8],"after":[100,9]},
            {"name":"both","before":[5,2],"after":[7,1]},
            {"name":"fit_data","before":null,"after":[12,4]},
            {"name":"tmp","before":[500,3],"after":null},
            {"name":"same","before":[3,3],"after":[3,3]},
            {"name":"line\nrm(all)","before":null,"after":[1,1]}]}"#).unwrap();
        let lines = change_lines(&e);
        assert_eq!(lines[0], p("sales: 10,000 → 9,412 rows (-588)", "sales: 10.000 → 9.412 filas (-588)"));
        assert_eq!(lines[1], p("wide: 8 → 9 columns (+1)", "wide: 8 → 9 columnas (+1)"));
        assert_eq!(lines[2], p("both: 5 → 7 rows (+2), 2 → 1 columns (-1)", "both: 5 → 7 filas (+2), 2 → 1 columnas (-1)"));
        assert_eq!(lines[3], p("fit_data: new, 12 × 4", "fit_data: nuevo, 12 × 4"));
        assert_eq!(lines[4], p("tmp: removed (it was 500 × 3)", "tmp: eliminado (era 500 × 3)"));
        assert_eq!(lines[5], p("same: changed, same shape (3 × 3)", "same: cambió, misma forma (3 × 3)"));
        assert!(!lines[6].contains('\n'), "a name can't break the line: {:?}", lines[6]);
        let t = script_text(std::slice::from_ref(&e), "r", "in this session (~/proj)");
        assert!(t.contains(&format!("#   {}\n", lines[0])), "{t}");
        // Under its request's header, before its code, and every one of them a comment.
        let head = t.find("# 10:42:13").unwrap();
        assert!(head < t.find(&lines[0]).unwrap() && t.find(&lines[0]).unwrap() < t.find("sales <- sales[").unwrap(), "{t}");
        for l in t.lines().filter(|l| l.contains("rm(all)")) {
            assert!(l.starts_with('#'), "{l}");
        }
        let d = digest("t", &[&e]);
        assert!(d.contains(&p("1 changed the shape of data", "1 cambiaron la forma de los datos")) && d.contains("corral audit --changes"), "{d}");
        let quiet = json::parse(r#"{"time":"2026-12-01 10:50:00","decision":"ran","lang":"r","code":"x <- 1"}"#).unwrap();
        assert!(change_lines(&quiet).is_empty() && !digest("t", &[&quiet]).contains("--changes"));
    }

    /// Saving says what went in, the session or a whole day in every console, and where.
    #[test]
    fn saving_says_what_went_in_and_where() {
        let today = saved_message("today (2026-12-01), in every console", "~/proj/agents-20261201-101500.R");
        assert!(today.contains("today (2026-12-01), in every console") && today.ends_with("~/proj/agents-20261201-101500.R"), "{today}");
        let mine = saved_message("in this session (~/proj)", "~/proj/agents-1.R");
        assert!(mine.contains("in this session (~/proj)"), "{mine}");
    }

    /// The script: what ran, in order and in the session's language, each under a comment
    /// with how it came to run; refusals and the other language only counted in the header.
    #[test]
    fn the_script_has_what_ran_in_order() {
        let e = |j: &str| json::parse(j).unwrap();
        let entries = vec![
            e(r#"{"time":"2026-11-30 14:03:10","decision":"ran","lang":"r","agent_pane":"w1:p2","code":"fit <- lm(mpg ~ wt, mtcars)"}"#),
            e(r#"{"time":"2026-11-30 14:05:00","decision":"refused","lang":"r","agent_pane":"w1:p2","asked":true,"code":"unlink('data', recursive = TRUE)"}"#),
            e(r#"{"time":"2026-11-30 14:06:30","decision":"ran","lang":"r","agent_pane":"w1:p2","asked":true,"why":["writes or moves files"],"code":"write.csv(df, 'out.csv')\n"}"#),
            e(r#"{"time":"2026-11-30 14:07:00","decision":"ran","lang":"sql","console":"r","agent_pane":"w1:p2","code":"corral_sql(\"SELECT 1\")"}"#),
            e(r#"{"time":"2026-11-30 14:08:00","decision":"ran","lang":"python","agent_pane":"w1:p2","code":"print(1)"}"#),
            e(r#"{"time":"2026-11-30 14:09:00","decision":"ran","lang":"r","agent_pane":"w1:p2","status":"error","code":"stop('no')"}"#),
            e(r#"{"time":"2026-11-30 14:10:00","decision":"ran","lang":"r","agent_pane":"w1:p2","status":"expired","code":"never_ran()"}"#),
            e(r#"{"time":"2026-11-30 14:11:00","decision":"ran","lang":"r","agent_pane":"w1:p2","status":"timeout","code":"maybe_ran()"}"#),
        ];
        let t = script_text(&entries, "r", "in this session (~/proj\nrm_all())");
        let at = |s: &str| t.find(s).unwrap_or_else(|| panic!("{s:?} not in:\n{t}"));
        assert!(at("fit <- lm") < at("write.csv(df, 'out.csv')") && at("write.csv") < at("corral_sql") && at("corral_sql") < at("stop('no')"));
        assert!(!t.contains("unlink") && !t.contains("print(1)") && !t.contains("never_ran") && !t.contains("maybe_ran"), "{t}");
        assert!(t.starts_with('#') && !t.starts_with("# coding"), "an R script has no Python declaration: {t}");
        // A Python script declares its encoding first, so a folder's name can't choose one.
        let py = script_text(&entries, "python", "in this session (/tmp/coding: unicode_escape \\x0aboom=1)");
        assert!(py.starts_with("# coding: utf-8\n"), "{py}");
        // A folder's name can't break out of the header's comment.
        assert!(t.lines().any(|l| l.starts_with('#') && l.contains("~/proj rm_all())")), "{t}");
        let p = |en: &str, es: &str| if crate::i18n::es() { es.to_string() } else { en.to_string() };
        assert!(t.contains(&p("1 the agent stopped waiting for", "1 que el agente dejó de esperar")), "{t}");
        assert!(t.contains(&p("# 14:06:30 · pane w1:p2 · approved by you: it writes or moves files", "# 14:06:30 · panel w1:p2 · aprobada por ti: writes or moves files")), "{t}");
        assert!(t.contains(&p("ran without asking · SQL", "corrió sin preguntar · SQL")), "{t}");
        assert!(t.contains(&p("ended in an error", "terminó con error")), "{t}");
        assert!(t.contains(&p("2 refused or not run aren't here", "2 rechazadas o que no corrieron")), "{t}");
        assert!(t.contains("--script --lang python"), "{t}");
        // Every line that isn't code is a comment: the file runs as it is.
        let code = ["fit <- lm(mpg ~ wt, mtcars)", "write.csv(df, 'out.csv')", "corral_sql(\"SELECT 1\")", "stop('no')"];
        assert!(t.lines().all(|l| l.is_empty() || l.starts_with('#') || code.contains(&l)), "{t}");
    }

    #[test]
    fn the_summary_counts_and_lists_your_decisions() {
        let p = |en: &str, es: &str| if crate::i18n::es() { es.to_string() } else { en.to_string() };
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
        assert!(d.contains(&p("5 requests, 14:02 to 14:48: 2 ran without asking, 2 approved by you, 1 refused",
                              "5 peticiones, de 14:02 a 14:48: 2 sin preguntar, 2 aprobadas por ti, 1 rechazadas")), "{d}");
        assert!(d.contains(&p("1 ended in an error", "1 terminaron con error")), "{d}");
        // The refused request also had an allowed kind: it didn't run because of the allowance.
        assert!(d.contains(&p("14:31  overwriting files", "14:31  sobrescribir archivos"))
                && d.contains(&p("1 request(s) ran without asking because of it", "1 petición(es) corrieron sin preguntar por eso")), "{d}");
        assert!(d.contains(&p("14:31  approved     writes or moves files: write.csv", "14:31  aprobada     writes or moves files: write.csv")), "{d}");
        assert!(d.contains(&p("14:44  refused      deletes files: unlink", "14:44  rechazada    deletes files: unlink"))
                && d.contains("unlink('out', …"), "{d}");
        assert!(d.contains(&p("14:48  approved, error every request asks", "14:48  aprobada, con error cada petición pregunta")), "{d}");
        assert!(!d.contains("summary(fit)"), "requests that ran without asking aren't listed: {d}");
        assert!(digest("Empty", &[]).contains(&p("No agent requests.", "No hay peticiones de agentes.")));
        // For the project: under its own title, and what ran because of a yes from before
        // this period names it.
        let lines = [
            r#"{"decision":"ran","access":"balanced","allowed":["secrets: $API_TOKEN"],"code":"load()","time":"2026-12-25 09:02:00"}"#,
            r#"{"decision":"ran","access":"balanced","asked":true,"why":["x"],"granted":["network: https://example.org/a.csv"],"granted_for":"project","code":"b","time":"2026-12-25 09:10:00"}"#,
        ];
        let entries: Vec<Value> = lines.iter().map(|l| json::parse(l).unwrap()).collect();
        let d = digest("Session", &entries.iter().collect::<Vec<_>>());
        assert!(d.contains(&p("You allowed for the project\n  09:10  https://example.org/a.csv", "Permitiste para el proyecto\n  09:10  https://example.org/a.csv"))
                && !d.contains(&p("rest of the session", "resto de la sesión")), "{d}");
        assert!(d.contains(&p("1 request(s) ran without asking because of what you allowed; from before: $API_TOKEN",
                              "1 petición(es) corrieron sin preguntar por lo que permitiste; de antes: $API_TOKEN")), "{d}");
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

    /// A copy gets the line as the log has it, or only its time and the SHA-256 of its
    /// bytes, which `corral audit --digests` lists the same way.
    #[test]
    fn a_copy_gets_the_line_or_its_fingerprint() {
        let line = r#"{"decision":"ran","code":"df <- subset(df, rut != '1-9')","time":"2026-12-10 17:03:00"}"#;
        assert_eq!(forwarded(line, false), line);
        let digest = json::parse(&forwarded(line, true)).unwrap();
        assert_eq!(digest.get("time").str(), Some("2026-12-10 17:03:00"));
        assert_eq!(digest.get("sha256").str(), Some(crate::sha256::sha256_hex(line.as_bytes()).as_str()));
        assert!(!forwarded(line, true).contains("subset"), "a fingerprint holds none of the code");
        // A line Corral can't read still gets a fingerprint, with no time.
        assert_eq!(json::parse(&forwarded("not json", true)).unwrap().get("time").str(), Some(""));
    }

    #[test]
    fn the_copy_goes_where_the_setting_says() {
        let cfg = |j: &str| json::parse(j).unwrap();
        assert_eq!(forward_command(&cfg("{}")), None);
        assert_eq!(forward_command(&cfg(r#"{"audit_forward":"off"}"#)), None);
        assert_eq!(forward_command(&cfg(r#"{"audit_forward":"  "}"#)), None);
        assert_eq!(forward_command(&cfg(r#"{"audit_forward":"system"}"#)).as_deref(), Some(system_log_command()));
        assert!(system_log_command().starts_with("logger -t corral"));
        assert_eq!(forward_command(&cfg(r#"{"audit_forward":" cat >> /srv/log "}"#)).as_deref(), Some("cat >> /srv/log"));
        assert!(!forward_digest(&cfg("{}")));
        assert!(forward_digest(&cfg(r#"{"audit_forward_content":"digest"}"#)));
    }

    /// corral doctor's word on the copy: only what was noted for the command in use counts,
    /// and the last failure is a problem only while nothing got there after it.
    #[test]
    fn doctor_says_how_the_copies_went() {
        let p = |en: &str, es: &str| if crate::i18n::es() { es.to_string() } else { en.to_string() };
        let state = |j: &str| json::parse(j).unwrap();
        let cmd = "logger -t corral";
        assert_eq!(forward_report(&state("{}"), cmd), (true, p("no line copied yet", "todavía no se copia ninguna línea")));
        let other = state(r#"{"command":"cat","failed":"2026-12-10 10:00:00","why":"status","status":1,"said":"x"}"#);
        assert!(forward_report(&other, cmd).0, "a failure of another command says nothing of this one");
        let ok = state(r#"{"command":"logger -t corral","ok":"2026-12-10 10:00:00"}"#);
        assert_eq!(forward_report(&ok, cmd), (true, p("the last one got there at 2026-12-10 10:00:00", "la última llegó a las 2026-12-10 10:00:00")));
        let failed = state(r#"{"command":"logger -t corral","ok":"2026-12-10 09:00:00","failed":"2026-12-10 10:00:00","why":"status","status":1,"said":"logger: socket /dev/log: No such file or directory"}"#);
        let (fine, said) = forward_report(&failed, cmd);
        assert!(!fine, "{said}");
        assert!(said.contains(&p("ended with status 1: logger: socket", "terminó con estado 1: logger: socket")), "{said}");
        let recovered = state(r#"{"command":"logger -t corral","ok":"2026-12-10 11:00:00","failed":"2026-12-10 10:00:00","why":"timeout"}"#);
        let (fine, said) = forward_report(&recovered, cmd);
        assert!(fine && said.contains("2026-12-10 11:00:00") && said.contains("60"), "{said}");
        // Within the same second, what came last decides.
        let same_second = state(r#"{"command":"logger -t corral","ok":"2026-12-10 10:00:00","failed":"2026-12-10 10:00:00","why":"timeout","last":"ok"}"#);
        assert!(forward_report(&same_second, cmd).0);
        let same_second = state(r#"{"command":"logger -t corral","ok":"2026-12-10 10:00:00","failed":"2026-12-10 10:00:00","why":"timeout","last":"failed"}"#);
        assert!(!forward_report(&same_second, cmd).0);
        let partial = state(r#"{"command":"logger -t corral","failed":"2026-12-10 10:00:00","why":"input","said":""}"#);
        let (fine, said) = forward_report(&partial, cmd);
        assert!(!fine && said.contains(&p("ended without taking the whole line", "terminó sin recibir la línea completa")), "{said}");
    }
}
