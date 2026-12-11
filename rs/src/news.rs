//! What's new: after an update, the next time Corral opens it shows the release notes
//! of every version since the one you had, in a herdr popup; `corral news` (and the
//! palette's "Help: what's new in this version of Corral") shows them again.
//!
//! The notes are the CHANGELOG.md that comes with the installed copy, so nothing is
//! fetched: it works offline and in the sensitive profile. The installer writes which
//! version an update came from (`updated_from` in its record); a fresh install has none,
//! so it shows nothing. The popup marks the notes seen when it shows them, so they show
//! once per update.

use crate::env;
use crate::i18n::tr;
use crate::json::{obj, Value};
use crate::term::{clip, out, Screen};
use crate::vars::Colors;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn usage() -> &'static str {
    tr("usage: corral news", "uso: corral news")
}

/// Which version's notes were shown last, and from which version on (`after`), so
/// `corral news` shows the same ones again.
fn seen_file() -> PathBuf {
    env::state_dir().join("news.json")
}

fn mark_seen(after: Option<&str>) {
    let mut v = obj(vec![("seen", VERSION.into())]);
    if let Some(a) = after {
        v.set("after", a.into());
    }
    // Whole or not at all: a half-written file would show the notes again.
    let _ = env::write_private(&seen_file(), v.to_json().as_bytes());
}

/// Text only: a control character in the changelog never reaches the terminal.
fn inert(line: &str) -> String {
    line.chars().map(|c| if c == '\t' { ' ' } else { c }).filter(|c| !c.is_control()).collect()
}

fn tuple(v: &str) -> (u32, u32, u32) {
    let mut it = v.trim_start_matches('v').split('.').map(|x| x.parse().unwrap_or(0));
    (it.next().unwrap_or(0), it.next().unwrap_or(0), it.next().unwrap_or(0))
}

/// The version after which the notes are new, when there are some to show: an update
/// (its record says where it came from) whose notes haven't been shown, for this very
/// version (a record from another build, or none, shows nothing).
fn due_after(record: &Value, seen: Option<&str>, current: &str) -> Option<String> {
    if record.get("version").str() != Some(current) || seen == Some(current) {
        return None;
    }
    let after = seen.or(record.get("updated_from").str())?;
    (tuple(after) < tuple(current)).then(|| after.to_string())
}

fn record() -> Value {
    env::read_json(&crate::install::manifest())
}

fn due() -> Option<String> {
    let seen = env::read_json(&seen_file()).get("seen").str().map(String::from);
    due_after(&record(), seen.as_deref(), VERSION)
}

/// Whether opening the workspace will show what's new: the offer to update waits for
/// another opening, so two popups never open at once.
pub(crate) fn due_now() -> bool {
    due().is_some()
}

/// Where the notes start: the version after which they are new; once shown, where those
/// started (two updates in a row show both again); else the one the last update came
/// from. None: only this version's.
fn since_with(record: &Value, news: &Value, current: &str) -> Option<String> {
    let seen = news.get("seen").str();
    due_after(record, seen, current).or_else(|| {
        let earlier = |v: &&str| tuple(v) < tuple(current);
        if seen == Some(current) {
            if let Some(a) = news.get("after").str().filter(earlier) {
                return Some(a.to_string());
            }
        }
        (record.get("version").str() == Some(current))
            .then(|| record.get("updated_from").str().filter(earlier).map(String::from))
            .flatten()
    })
}

fn since() -> Option<String> {
    since_with(&record(), &env::read_json(&seen_file()), VERSION)
}

/// The sections of `changelog` for the versions after `after` (None: only `upto`'s) up
/// to `upto`, newest first: (version, its text).
fn sections(changelog: &str, after: Option<&str>, upto: &str) -> Vec<(String, String)> {
    let wanted = |v: &str| match after {
        Some(a) => tuple(v) > tuple(a) && tuple(v) <= tuple(upto),
        None => tuple(v) == tuple(upto),
    };
    let mut found = Vec::new();
    let mut current: Option<(String, String)> = None;
    for line in changelog.lines().map(inert) {
        if let Some(head) = line.strip_prefix("## ") {
            found.extend(current.take());
            let v = head.trim().to_string();
            if v.starts_with(|c: char| c.is_ascii_digit()) && wanted(&v) {
                current = Some((v, String::new()));
            }
        } else if let Some((_, text)) = current.as_mut() {
            text.push_str(&line);
            text.push('\n');
        }
    }
    found.extend(current);
    found
}

/// The line under `version`'s heading that sums it up, as plain text for a notice: its
/// first paragraph, without Markdown's ** and backticks. None when the section isn't in
/// `changelog` or opens with its list.
pub fn summary(changelog: &str, version: &str) -> Option<String> {
    let (_, body) = sections(changelog, None, version).into_iter().next()?;
    let lines: Vec<&str> = body.lines().map(str::trim).skip_while(|l| l.is_empty()).take_while(|l| !l.is_empty()).collect();
    if lines.first().is_none_or(|l| l.starts_with("- ") || l.starts_with("* ") || l.starts_with('#')) {
        return None;
    }
    let text = lines.join(" ").replace("**", "").replace('`', "");
    Some(text.split_whitespace().collect::<Vec<_>>().join(" "))
}

fn changelog() -> String {
    std::fs::read_to_string(env::repo().join("CHANGELOG.md")).unwrap_or_default()
}

// ----------------------------------------------------------------------- rendering

#[derive(Clone, Copy, PartialEq, Debug)]
enum Style {
    Plain,
    Bold,
    Code,
    Title,
}

type Row = Vec<(char, Style)>;

fn styled(s: &str, style: Style) -> Row {
    s.chars().map(|c| (c, style)).collect()
}

/// Markdown's inline marks read: **bold**, `code`, [text](link) as its text.
fn spans(text: &str) -> Row {
    let c: Vec<char> = text.chars().collect();
    let mut row = Vec::new();
    let (mut bold, mut i) = (false, 0);
    let plain = |bold: bool| if bold { Style::Bold } else { Style::Plain };
    while i < c.len() {
        if c[i] == '*' && c.get(i + 1) == Some(&'*') {
            bold = !bold;
            i += 2;
            continue;
        }
        if c[i] == '`' {
            if let Some(end) = c[i + 1..].iter().position(|&x| x == '`') {
                row.extend(c[i + 1..i + 1 + end].iter().map(|&x| (x, Style::Code)));
                i += end + 2;
                continue;
            }
        }
        if c[i] == '[' {
            let close = c[i..].iter().position(|&x| x == ']').map(|n| i + n);
            if let Some(close) = close.filter(|&n| c.get(n + 1) == Some(&'(')) {
                if let Some(end) = c[close..].iter().position(|&x| x == ')') {
                    row.extend(spans(&c[i + 1..close].iter().collect::<String>()).into_iter()
                        .map(|(x, s)| (x, if s == Style::Plain { plain(bold) } else { s })));
                    i = close + end + 1;
                    continue;
                }
            }
        }
        row.push((c[i], plain(bold)));
        i += 1;
    }
    row
}

/// Styled text wrapped to `width`, the first row after `first`, the rest after `rest`
/// (a bullet's hanging indent). A word longer than a row is cut.
fn wrap_spans(text: &[(char, Style)], width: usize, first: &str, rest: &str) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut row = styled(first, Style::Plain);
    let mut start = row.len();
    for word in text.split(|(c, _)| *c == ' ').filter(|w| !w.is_empty()) {
        let mut word = word;
        loop {
            let used = row.len() > start;
            let need = word.len() + usize::from(used);
            if row.len() + need <= width {
                if used {
                    row.push((' ', Style::Plain));
                }
                row.extend_from_slice(word);
                break;
            }
            if used {
                rows.push(std::mem::replace(&mut row, styled(rest, Style::Plain)));
                start = row.len();
                continue;
            }
            // Longer than a whole row: as much as fits, the rest on the next.
            let fit = width.saturating_sub(row.len()).max(1);
            row.extend_from_slice(&word[..fit.min(word.len())]);
            word = &word[fit.min(word.len())..];
            if word.is_empty() {
                break;
            }
            rows.push(std::mem::replace(&mut row, styled(rest, Style::Plain)));
            start = row.len();
        }
    }
    rows.push(row);
    rows
}

/// A paragraph, a bullet, a sub-bullet or a heading of a version's notes.
struct Block {
    first: &'static str,
    rest: &'static str,
    text: String,
    heading: bool,
    /// Goes right under the one before, without a blank row (sub-bullets).
    tight: bool,
}

fn blocks(body: &str) -> Vec<Block> {
    let mut list: Vec<Block> = Vec::new();
    let (mut open, mut in_sub) = (false, false);
    let block = |first, rest, text: &str, tight| Block { first, rest, text: text.to_string(), heading: false, tight };
    for line in body.lines() {
        let t = line.trim();
        let indented = line.starts_with(' ');
        if t.is_empty() {
            open = false;
        } else if let Some(h) = t.strip_prefix("### ").or_else(|| t.strip_prefix("#### ")) {
            list.push(Block { heading: true, ..block("", "", h, false) });
            (open, in_sub) = (false, false);
        } else if let Some(b) = t.strip_prefix("- ").filter(|_| !indented) {
            list.push(block("• ", "  ", b, false));
            (open, in_sub) = (true, false);
        } else if let Some(b) = t.strip_prefix("- ") {
            list.push(block("  ◦ ", "    ", b, true));
            (open, in_sub) = (true, true);
        } else if indented && in_sub {
            // The bullet goes on after its sub-bullets.
            list.push(block("  ", "  ", t, true));
            (open, in_sub) = (true, false);
        } else if let Some(last) = list.last_mut().filter(|_| open) {
            last.text.push(' ');
            last.text.push_str(t);
        } else {
            list.push(block("", "", t, false));
            open = true;
        }
    }
    list
}

/// A version's notes as rows of styled text: its title, then each block.
fn render(version: &str, body: &str, width: usize) -> Vec<Row> {
    let width = width.max(20);
    let mut rows = vec![styled(&format!("Corral {version}"), Style::Title)];
    for b in blocks(body) {
        if !b.tight {
            rows.push(Vec::new());
        }
        let text = if b.heading { styled(&b.text, Style::Bold) } else { spans(&b.text) };
        rows.extend(wrap_spans(&text, width, b.first, b.rest));
    }
    rows.push(Vec::new());
    rows
}

fn plain(row: &[(char, Style)]) -> String {
    row.iter().map(|(c, _)| *c).collect()
}

/// A row with its styles as terminal colours.
fn painted(row: &[(char, Style)], c: &Colors) -> String {
    let mut s = String::new();
    let mut last = None;
    for &(ch, style) in row {
        if last != Some(style) {
            s.push_str("\x1b[0m");
            s.push_str(&match style {
                Style::Plain => c.text.clone(),
                Style::Bold => format!("\x1b[1m{}", c.text),
                Style::Code => c.accent.clone(),
                Style::Title => format!("\x1b[1m{}", c.accent),
            });
            last = Some(style);
        }
        s.push(ch);
    }
    s.push_str("\x1b[0m");
    s
}

/// The notes from `after` (None: this version's only), as rows `width` wide.
fn notes(after: Option<&str>, width: usize) -> Vec<Row> {
    let found = sections(&changelog(), after, VERSION);
    if found.is_empty() {
        let none = trf!("No release notes for Corral {VERSION} in {}.", "No hay notas de Corral {VERSION} en {}.",
                        env::repo().join("CHANGELOG.md").display());
        return wrap_spans(&styled(&none, Style::Plain), width, "", "");
    }
    found.iter().flat_map(|(v, body)| render(v, body, width)).collect()
}

/// The title, and which versions the notes cover when they are more than this one.
fn title(after: Option<&str>) -> (String, String) {
    let t = trf!("What's new in Corral {VERSION}", "Novedades de Corral {VERSION}");
    let found = sections(&changelog(), after, VERSION);
    let span = match found.last().map(|(v, _)| v.as_str()) {
        Some(oldest) if found.len() > 1 => trf!(" · {oldest} to {VERSION}", " · de la {oldest} a la {VERSION}"),
        _ => String::new(),
    };
    (t, span)
}

// ----------------------------------------------------------------------- commands

/// `corral news`: from the palette, the popup; in a terminal, the notes printed.
pub fn run(args: &[String]) -> Result<(), String> {
    if env::wants_help(args) {
        println!("{}", usage());
        return Ok(());
    }
    if let Some(bad) = args.first() {
        return Err(trf!("unknown option {bad}\n{}", "opción desconocida {bad}\n{}", usage()));
    }
    if std::env::var_os("HERDR_PLUGIN_ID").is_some() {
        return crate::vars::open_popup("news", &[]);
    }
    use std::io::IsTerminal;
    let after = since();
    let width = crate::term::size().0.clamp(40, 100);
    let colors = std::io::stdout().is_terminal().then(Colors::load);
    let (t, s) = title(after.as_deref());
    let mut rows = vec![styled(&format!("{t}{s}"), Style::Title), Vec::new()];
    rows.extend(notes(after.as_deref(), width));
    for row in rows {
        match &colors {
            Some(c) => println!("{}", painted(&row, c)),
            None => println!("{}", plain(&row)),
        }
    }
    // Read at a terminal: seen. An agent reading them (no terminal) leaves the popup to you.
    if colors.is_some() {
        mark_seen(after.as_deref());
    }
    Ok(())
}

/// Start `corral _news-due` without waiting for it, when an update's notes are due: the
/// layout never waits for the popup.
pub fn show_when_due() {
    if due().is_none() {
        return;
    }
    let Ok(exe) = std::env::current_exe() else { return };
    use std::os::unix::process::CommandExt;
    let _ = std::process::Command::new(exe).arg("_news-due").arg(std::process::id().to_string())
        .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null())
        .process_group(0).spawn();
}

/// `corral _news-due PID`, started in the background when a layout opens: wait for that
/// layout (PID) to finish arranging its panes, so the popup doesn't open under it, then
/// open the popup, if no other layout opened at the same time did.
pub fn run_due(args: &[String]) -> Result<(), String> {
    after_layout(args.first());
    if due().is_none() || !claim() {
        return Ok(());
    }
    open_claimed("news", &claim_file())
}

/// Wait for the layout that started this helper (`pid`, its process) to finish arranging
/// its panes, 30 s at most, so a popup doesn't open under it.
pub(crate) fn after_layout(pid: Option<&String>) {
    if let Some(pid) = pid.and_then(|p| p.parse::<i64>().ok()) {
        let until = Instant::now() + Duration::from_secs(30);
        while crate::os::pid_alive(pid) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    std::thread::sleep(Duration::from_millis(300));
}

/// Open the popup `entrypoint` with `claim` taken. Not opened: the claim goes back, so the
/// next layout tries; only this helper's claim, never another's.
pub(crate) fn open_claimed(entrypoint: &str, claim: &std::path::Path) -> Result<(), String> {
    let opened = crate::vars::open_popup(entrypoint, &[]);
    if opened.is_err() && std::fs::read_to_string(claim).is_ok_and(|c| c == mine()) {
        let _ = std::fs::remove_file(claim);
    }
    opened
}

/// What this helper writes in its claim.
fn mine() -> String {
    std::process::id().to_string()
}

fn claim_file() -> PathBuf {
    env::state_dir().join(format!("news-{VERSION}.claim"))
}

/// This layout's turn to open the popup: the first to create the claim, so two layouts
/// opened at once open one. A claim older than a minute (a popup that never drew) is
/// taken again.
fn claim() -> bool {
    claim_at(&claim_file())
}

pub(crate) fn claim_at(path: &std::path::Path) -> bool {
    use std::io::Write;
    let take = || std::fs::OpenOptions::new().write(true).create_new(true).open(path)
        .is_ok_and(|mut f| f.write_all(mine().as_bytes()).is_ok());
    if take() {
        return true;
    }
    let stale = std::fs::metadata(path).and_then(|m| m.modified()).ok()
        .and_then(|t| t.elapsed().ok()).is_some_and(|age| age > Duration::from_secs(60));
    // A stale claim is moved aside first: only one helper's move succeeds, and only that
    // one tries to take it.
    let aside = path.with_extension(format!("stale-{}", mine()));
    if stale && std::fs::rename(path, &aside).is_ok() {
        let _ = std::fs::remove_file(&aside);
        return take();
    }
    false
}

/// `corral _news`: the popup, scrolled with the arrows or the wheel, closed with Enter,
/// Esc or q.
pub fn popup() -> Result<(), String> {
    let Some(scr) = Screen::enter(true) else { return Err(tr("not a terminal", "no hay una terminal").into()) };
    let after = since();
    // Without notes to show (a build whose CHANGELOG lacks them) nothing counts as seen.
    let mut marked = sections(&changelog(), after.as_deref(), VERSION).is_empty();
    let (t, since_text) = title(after.as_deref());
    let mut top = 0usize;
    let mut drawn = (0, 0, usize::MAX);
    let mut laid: (usize, Vec<Row>) = (0, Vec::new());
    loop {
        let (cols, rows) = scr.size();
        let w = cols.saturating_sub(4).max(20);
        if laid.0 != w {
            laid = (w, notes(after.as_deref(), w));
        }
        let area = rows.saturating_sub(4).max(1);
        top = top.min(laid.1.len().saturating_sub(area));
        if drawn != (cols, rows, top) {
            drawn = (cols, rows, top);
            let c = Colors::load();
            let mut f = String::from("\x1b[2J");
            let room = w.saturating_sub(crate::term::width(&t));
            f += &format!("\x1b[1;3H\x1b[1m{}{}\x1b[0m{}{}\x1b[0m", c.accent, clip(&t, w), c.muted, clip(&since_text, room));
            for (i, row) in laid.1.iter().skip(top).take(area).enumerate() {
                f += &format!("\x1b[{};3H{}", 3 + i, painted(row, &c));
            }
            let below = laid.1.len().saturating_sub(top + area);
            let more = if below > 0 { trf!("↓ {below} more lines · ", "↓ {below} líneas más · ") } else { String::new() };
            let foot = trf!("{more}Enter or Esc close · corral news shows it again", "{more}Enter o Esc cierran · corral news lo vuelve a mostrar");
            f += &format!("\x1b[{};3H{}{}\x1b[0m", rows, c.muted, clip(&foot, w));
            out(&f);
            // Shown: seen, so it doesn't open again for this version.
            if !marked {
                mark_seen(after.as_deref());
                marked = true;
            }
        }
        let Some(key) = scr.key(500) else { continue };
        let page = area.saturating_sub(1).max(1);
        match key.as_str() {
            "enter" | "esc" | "q" | "quit" => return Ok(()),
            "down" | "j" => top += 1,
            "up" | "k" => top = top.saturating_sub(1),
            "pgdn" | " " => top += page,
            "pgup" => top = top.saturating_sub(page),
            "home" | "g" => top = 0,
            "end" | "G" => top = usize::MAX,
            k if k.starts_with("mouse:64:") => top = top.saturating_sub(3),
            k if k.starts_with("mouse:65:") => top += 3,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOG: &str = "# Changelog\n\nIntro.\n\n## Unreleased\n\n- **Next.** Not yet.\n\n## 0.3.5\n\nSummary five.\n\n- **Pane.** It follows `corral profile` at once.\n- **Bars.** See [Performance](https://x/p.html).\n\n## 0.3.4\n\nSummary four.\n\n### Fixes\n\n- Faster:\n  - Parquet: 14 ms.\n  - CSV: 348 ms.\n  DuckDB closes after 30 s.\n\n## 0.3.3\n\nSummary three.\n";

    #[test]
    fn a_version_sums_itself_up_in_its_first_paragraph() {
        assert_eq!(summary(LOG, "0.3.5").as_deref(), Some("Summary five."));
        assert_eq!(summary(LOG, "0.3.3").as_deref(), Some("Summary three."));
        assert_eq!(summary(LOG, "9.9.9"), None);
        // Plain text: no Markdown, one line.
        let log = "## 1.0.0\n\nRuns `corral render` and **more**\nover two lines.\n\n- **Item.** Text.\n";
        assert_eq!(summary(log, "1.0.0").as_deref(), Some("Runs corral render and more over two lines."));
        // A section that opens with its list has no summary.
        assert_eq!(summary("## 0.1.0\n\n- MIT license.\n", "0.1.0"), None);
    }

    /// The daily check reads only the start of a version's CHANGELOG.md (32 KB): enough
    /// for the newest section's summary, with the file cut anywhere after it.
    #[test]
    fn the_start_of_the_changelog_has_the_newest_summary() {
        let log = include_str!("../../CHANGELOG.md");
        let newest = log.lines().filter_map(|l| l.strip_prefix("## ")).find(|v| v.starts_with(|c: char| c.is_ascii_digit())).unwrap();
        let mut cut = 32_768.min(log.len());
        while !log.is_char_boundary(cut) {
            cut -= 1;
        }
        let line = summary(&log[..cut], newest).unwrap_or_else(|| panic!("no summary for {newest}"));
        assert!(line.len() > 40 && !line.contains('`') && !line.contains("**"), "{line}");
    }

    fn text(rows: &[Row]) -> Vec<String> {
        rows.iter().map(|r| plain(r)).collect()
    }

    #[test]
    fn the_notes_since_the_version_you_had() {
        let s = sections(LOG, Some("0.3.3"), "0.3.5");
        assert_eq!(s.iter().map(|(v, _)| v.as_str()).collect::<Vec<_>>(), ["0.3.5", "0.3.4"]);
        assert!(s[0].1.contains("Summary five.") && !s[0].1.contains("Summary four."));
        assert!(sections(LOG, Some("0.3.5"), "0.3.5").is_empty());
        // Without a version to start after, only this one's.
        assert_eq!(sections(LOG, None, "0.3.4").iter().map(|(v, _)| v.as_str()).collect::<Vec<_>>(), ["0.3.4"]);
        // Unreleased is never shown.
        assert!(!sections(LOG, Some("0.0.1"), "9.9.9").iter().any(|(v, _)| v == "Unreleased"));
    }

    #[test]
    fn they_show_once_after_an_update() {
        let record = |v: &str, from: Option<&str>| {
            let mut r = obj(vec![("version", v.into())]);
            if let Some(f) = from {
                r.set("updated_from", f.into());
            }
            r
        };
        // An update not seen yet: since the version it came from.
        assert_eq!(due_after(&record("0.3.6", Some("0.3.4")), None, "0.3.6").as_deref(), Some("0.3.4"));
        // An earlier update's notes seen, then two updates without opening Corral: since those.
        assert_eq!(due_after(&record("0.3.7", Some("0.3.6")), Some("0.3.5"), "0.3.7").as_deref(), Some("0.3.5"));
        // Shown already, a fresh install (nothing it came from), another build's record,
        // no record, or going back to an older version: nothing.
        assert_eq!(due_after(&record("0.3.6", Some("0.3.4")), Some("0.3.6"), "0.3.6"), None);
        assert_eq!(due_after(&record("0.3.6", None), None, "0.3.6"), None);
        assert_eq!(due_after(&record("0.3.5", Some("0.3.4")), None, "0.3.6"), None);
        assert_eq!(due_after(&Value::obj(), None, "0.3.6"), None);
        assert_eq!(due_after(&record("0.3.5", Some("0.3.6")), None, "0.3.5"), None);
    }

    #[test]
    fn shown_again_from_where_they_started() {
        let record = obj(vec![("version", "0.3.7".into()), ("updated_from", "0.3.6".into())]);
        // Two updates without opening Corral: from the last version whose notes you saw.
        let before = obj(vec![("seen", "0.3.5".into())]);
        assert_eq!(since_with(&record, &before, "0.3.7").as_deref(), Some("0.3.5"));
        // Shown: corral news shows the same ones again.
        let shown = obj(vec![("seen", "0.3.7".into()), ("after", "0.3.5".into())]);
        assert_eq!(since_with(&record, &shown, "0.3.7").as_deref(), Some("0.3.5"));
        // Shown without a start (a fresh install's corral news): since the last update, if any.
        assert_eq!(since_with(&record, &obj(vec![("seen", "0.3.7".into())]), "0.3.7").as_deref(), Some("0.3.6"));
        assert_eq!(since_with(&obj(vec![("version", "0.3.7".into())]), &Value::obj(), "0.3.7"), None);
    }

    #[test]
    fn control_characters_never_reach_the_terminal() {
        let log = "## 0.3.5.\x1b[2J\n\n- Bad \x1b]0;title\x07 and \x1b[2J here.\tTab.\n";
        let (version, body) = &sections(log, None, "0.3.5")[0];
        assert!(!body.chars().any(|c| c.is_control() && c != '\n'), "{body:?}");
        assert!(body.contains("Tab."));
        // The heading too: it becomes the version's title row.
        assert!(!version.chars().any(char::is_control), "{version:?}");
    }

    #[test]
    fn one_helper_opens_the_popup() {
        let dir = std::env::temp_dir().join(format!("corral-news-claim-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("news-9.9.9.claim");
        assert!(claim_at(&path), "the first helper didn't get its turn");
        assert!(!claim_at(&path), "a second helper got a turn too");
        // A popup that never drew: after a minute its claim is taken again, once.
        let old = std::time::SystemTime::now() - Duration::from_secs(120);
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(old).unwrap();
        assert!(claim_at(&path), "a stale claim wasn't taken again");
        assert!(!claim_at(&path), "a taken-again claim was taken twice");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn notes_read_as_text_with_their_marks() {
        let rows = render("0.3.5", &sections(LOG, None, "0.3.5")[0].1, 40);
        let t = text(&rows);
        assert_eq!(t[0], "Corral 0.3.5");
        assert!(t.iter().any(|l| l == "Summary five."), "{t:?}");
        // A bullet keeps its hanging indent when it wraps, and loses Markdown's marks.
        let i = t.iter().position(|l| l.starts_with("• Pane.")).unwrap();
        assert_eq!(t[i], "• Pane. It follows corral profile at");
        assert_eq!(t[i + 1], "  once.");
        assert!(t.iter().any(|l| l == "• Bars. See Performance."), "{t:?}");
        // Bold and code keep their style.
        assert_eq!(rows[i][2].1, Style::Bold);
        assert!(rows[i].iter().any(|(c, s)| *c == 'c' && *s == Style::Code));
        assert!(rows.iter().all(|r| r.len() <= 40));
    }

    #[test]
    fn headings_and_sub_bullets_keep_their_place() {
        let t = text(&render("0.3.4", &sections(LOG, None, "0.3.4")[0].1, 60));
        let at = |s: &str| t.iter().position(|l| l == s).unwrap_or_else(|| panic!("{s:?} not in {t:?}"));
        let fixes = at("Fixes");
        assert_eq!(t[fixes - 1], "");
        let parquet = at("  ◦ Parquet: 14 ms.");
        assert_eq!(t[parquet - 1], "• Faster:");
        assert_eq!(t[parquet + 1], "  ◦ CSV: 348 ms.");
        assert_eq!(t[parquet + 2], "  DuckDB closes after 30 s.");
    }

    #[test]
    fn a_word_longer_than_a_row_is_cut() {
        let rows = wrap_spans(&styled("see averyveryverylongword end", Style::Plain), 10, "• ", "  ");
        assert!(rows.iter().all(|r| r.len() <= 10), "{:?}", text(&rows));
        assert_eq!(text(&rows).concat().replace(' ', "").replace('•', ""), "seeaveryveryverylongwordend");
    }

    #[test]
    fn every_version_has_its_notes() {
        // The CHANGELOG that ships with this build has this version's section.
        let log = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../CHANGELOG.md")).unwrap();
        let mine = sections(&log, None, VERSION);
        assert_eq!(mine.len(), 1, "CHANGELOG.md has no ## {VERSION}");
        assert!(render(VERSION, &mine[0].1, 80).len() > 3);
    }
}
