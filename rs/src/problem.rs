//! When something you asked Corral for can't be done, you see why. A command herdr runs
//! for Corral's plugin (an action from Corral's palette or a herdr key, or what such a
//! command leaves running) has no terminal: herdr keeps what it prints in its plugin log
//! (`herdr plugin log list`), and its notices are toasts, which herdr 0.9.5 ships turned
//! off (`ui.toast.delivery = "off"`). There the reason opens in a small popup,
//! `corral _problem`, until Enter or Esc closes it. In a terminal it is printed, as
//! always, and inside herdr its notice goes too. macOS, Linux and WSL alike: the popup is
//! herdr's, and its keys are the terminal's.

use crate::env;
use crate::i18n::tr;
use crate::term::{cells, clip, clusters, out, visible, Screen};
use crate::vars::Colors;
use std::io::IsTerminal;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// A popup said it already: the error the command returns after it doesn't open another.
static SHOWN: AtomicBool = AtomicBool::new(false);

/// How long the popup ignores Enter and Esc: a key meant for the palette (its Enter, held)
/// or for the pane you were typing in doesn't close it unread.
const GUARD: Duration = Duration::from_millis(600);

/// How long the popup stays without a key: herdr shows one popup at a time, and a request
/// waiting for your approval opens only once this one is gone (it waits five minutes).
const LINGER: Duration = Duration::from_secs(60);

/// Whether nobody reads what this command prints: herdr runs it for Corral's plugin, and
/// its stderr goes to herdr's log, or nowhere. A popup of the plugin has a terminal.
pub fn unseen() -> bool {
    std::env::var_os("HERDR_PLUGIN_ID").is_some() && !std::io::stderr().is_terminal()
}

/// Something you asked for can't be done: why, where you see it. From the plugin, in the
/// popup (and on stderr, which herdr's log keeps); elsewhere as env::notify says it.
pub fn show(title: &str, body: &str) {
    show_private(title, body, body);
}

/// show for a `body` with a secret in it (Mirador's address carries its token): the popup
/// or your terminal give it whole, and herdr's log and its toast, which take it out of
/// Corral, get `public`, the same without the secret.
pub fn show_private(title: &str, body: &str, public: &str) {
    if !unseen() {
        // As env::notify, with the secret only on the terminal.
        if body.is_empty() {
            eprintln!("corral: {title}");
        } else {
            eprintln!("corral: {title}: {body}");
        }
        env::toast(title, public);
        return;
    }
    eprintln!("corral: {title}: {public}");
    if !open(title, body) {
        env::toast(title, public);
    }
}

/// main's last word on a command that failed, after printing why: when herdr ran it for
/// the plugin, the popup says it too, under the action's name as the palette shows it.
/// Corral's own `_` commands are popups, which show their errors, or run in the
/// background, where a failure (a check for a new version without a network) is
/// nobody's business.
pub fn failed(args: &[String], err: &str) {
    if !unseen() || SHOWN.load(Ordering::Relaxed) || args.first().is_none_or(|a| a.starts_with('_')) {
        return;
    }
    let title = std::env::var("HERDR_PLUGIN_ACTION_ID").ok()
        .and_then(|id| crate::shortcuts::action_text(&id))
        .unwrap_or_else(|| format!("corral {}", args.join(" ")));
    if !open(&title, err) {
        env::toast(&title, err);
    }
}

/// The popup, for a command herdr didn't start for the plugin but whose output nobody
/// reads either: R starts some with it thrown away (its plot viewer). Only inside herdr;
/// whether it opened.
pub fn open_in_herdr(title: &str, body: &str) -> bool {
    std::env::var("HERDR_ENV").as_deref() == Ok("1") && open(title, body)
}

/// The popup with `title` and `body`; false when herdr didn't open it (a plugin manifest
/// from before it, or another popup that kept herdr busy).
fn open(title: &str, body: &str) -> bool {
    let opened = crate::vars::open_popup("problem", &[("CORRAL_PROBLEM_TITLE", title), ("CORRAL_PROBLEM_TEXT", body)]).is_ok();
    if opened {
        SHOWN.store(true, Ordering::Relaxed);
    }
    opened
}

/// `corral _problem`, the popup: CORRAL_PROBLEM_TITLE, then CORRAL_PROBLEM_TEXT, wrapped to
/// its width, until Enter or Esc, or a minute without a key (LINGER). What doesn't fit
/// scrolls with the arrows and the page keys, and the foot says how much is below.
pub fn popup() -> Result<(), String> {
    let title = std::env::var("CORRAL_PROBLEM_TITLE").unwrap_or_default();
    let text = std::env::var("CORRAL_PROBLEM_TEXT").unwrap_or_default();
    let Some(scr) = Screen::enter(false) else { return Err(tr("not a terminal", "no hay una terminal").into()) };
    let opened = Instant::now();
    let (mut top, mut drawn, mut touched) = (0, None, Instant::now());
    loop {
        if touched.elapsed() >= LINGER {
            return Ok(());
        }
        let (cols, rows) = scr.size();
        let lines = layout(&title, &text, text_width(cols));
        let area = text_rows(rows);
        top = top.min(lines.len().saturating_sub(area));
        if drawn != Some((cols, rows, top)) {
            drawn = Some((cols, rows, top));
            draw(&Colors::load(), (cols, rows), &lines, top);
        }
        let Some(key) = scr.key(500) else { continue };
        if closes(&key, opened.elapsed()) {
            return Ok(());
        }
        touched = Instant::now();
        top = scrolled(&key, top, area);
    }
}

/// The columns the text takes, inside the popup's margins.
fn text_width(cols: usize) -> usize {
    cols.saturating_sub(4).max(10)
}

/// The rows the text takes: from the second row to the one above the blank row over the foot.
fn text_rows(rows: usize) -> usize {
    rows.saturating_sub(3).max(1)
}

/// The first row shown after `key`, with `area` rows in view: the arrows (or j and k) move
/// a row, Page Up and Page Down (or space) a page, Home and End to either end. The caller
/// keeps it from passing the last page.
fn scrolled(key: &str, top: usize, area: usize) -> usize {
    match key {
        "down" | "j" => top + 1,
        "up" | "k" => top.saturating_sub(1),
        "pgdn" | " " => top + area,
        "pgup" => top.saturating_sub(area),
        "home" => 0,
        "end" => usize::MAX,
        _ => top,
    }
}

/// Enter or Esc close the popup once its guard is over; Ctrl+C, or its terminal going
/// away, at once.
fn closes(key: &str, open_for: Duration) -> bool {
    key == "quit" || (matches!(key, "enter" | "esc") && open_for >= GUARD)
}

/// The popup's rows from `top`, as many as fit, and its foot.
fn draw(c: &Colors, (cols, rows): (usize, usize), lines: &[(bool, String)], top: usize) {
    let area = text_rows(rows);
    let mut f = String::from("\x1b[2J");
    for (i, (heading, line)) in lines.iter().skip(top).take(area).enumerate() {
        let style = if *heading { format!("\x1b[1m{}", c.accent) } else { c.text.clone() };
        f += &format!("\x1b[{};3H{style}{line}\x1b[0m", 2 + i);
    }
    let below = lines.len().saturating_sub(top + area);
    f += &format!("\x1b[{rows};3H{}{}\x1b[0m", c.muted, clip(&foot(top > 0, below), text_width(cols)));
    out(&f);
}

/// The foot: how to read what doesn't fit, first, so a narrow popup keeps it; then how to close.
fn foot(above: bool, below: usize) -> String {
    let close = tr("Enter or Esc close this window", "Enter o Esc cierran esta ventana");
    match (above, below) {
        (_, 0) if !above => close.to_string(),
        (_, 0) => format!("{} · {close}", tr("↑ more above", "↑ hay más arriba")),
        (_, n) => format!("{} · {close}", trf!("↓ {n} more below", "↓ {n} más abajo")),
    }
}

/// The popup's rows at `width`: the title (true: drawn as a heading), a blank row, and the
/// text, each line wrapped. What a terminal would hide or act on shows (term::visible).
fn layout(title: &str, text: &str, width: usize) -> Vec<(bool, String)> {
    let mut rows: Vec<(bool, String)> = fold(&visible(title, true).0, width).into_iter().map(|r| (true, r)).collect();
    rows.push((false, String::new()));
    for line in text.trim_end().lines() {
        rows.extend(fold(&visible(line, true).0, width).into_iter().map(|r| (false, r)));
    }
    rows
}

/// One line wrapped at word boundaries to `cols` columns, keeping its indentation on each
/// row; a word longer than a row is cut. Columns as the terminal draws them (term::cells):
/// a CJK character takes two, and a row counted in characters would pass the popup's edge,
/// where the terminal wraps it onto the next row, which then draws over it.
pub(crate) fn fold(line: &str, cols: usize) -> Vec<String> {
    let indent = &line[..line.len() - line.trim_start().len()];
    // An indentation wider than half a row keeps half of it: the rest of the row is the words'.
    let indent = if cells(indent) * 2 <= cols { indent.to_string() } else { " ".repeat(cols / 2) };
    let room = cols.saturating_sub(cells(&indent)).max(1);
    let mut rows: Vec<String> = Vec::new();
    let (mut row, mut used) = (String::new(), 0);
    for mut word in line.split_whitespace() {
        loop {
            let need = cells(word) + usize::from(!row.is_empty());
            if used + need <= room {
                if !row.is_empty() {
                    row.push(' ');
                }
                row.push_str(word);
                used += need;
                break;
            }
            if !row.is_empty() {
                rows.push(std::mem::take(&mut row));
                used = 0;
                continue;
            }
            // Longer than a whole row: as much as fits, the rest on the next.
            let (head, rest) = split_at_cells(word, room);
            rows.push(head.to_string());
            word = rest;
            if word.is_empty() {
                break;
            }
        }
    }
    if !row.is_empty() || rows.is_empty() {
        rows.push(row);
    }
    rows.into_iter().map(|r| format!("{indent}{r}")).collect()
}

/// `word` cut after the characters that fit in `room` columns, and at least one, so a row
/// one column wide still takes a wide character and the wrap goes on. A character keeps
/// the marks after it (term::clusters): U+FE0F on a row of its own would draw nothing.
fn split_at_cells(word: &str, room: usize) -> (&str, &str) {
    let (mut used, mut at) = (0, 0);
    for (piece, w) in clusters(word) {
        if at > 0 && used + w > room {
            break;
        }
        used += w;
        at += piece.len();
    }
    word.split_at(at)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_wrap_at_words_and_keep_their_indent() {
        let rows = fold("no document to render: open it in the script editor", 20);
        assert_eq!(rows, ["no document to", "render: open it in", "the script editor"]);
        assert!(rows.iter().all(|r| cells(r) <= 20));
        // A path longer than a row is cut; the indentation of a listed file stays.
        assert_eq!(fold("  /home/ana/checkpoints/abcdef", 12), ["  /home/ana/", "  checkpoint", "  s/abcdef"]);
        assert_eq!(fold("", 10), [""]);
        assert_eq!(fold("año ñandú", 5), ["año", "ñandú"]);
        // An indentation wider than the row leaves room for the words, within the row.
        let deep = fold(&format!("{}first second", " ".repeat(30)), 12);
        assert!(deep.iter().all(|r| cells(r) <= 12) && deep.concat().contains("first"), "{deep:?}");
    }

    #[test]
    fn wide_characters_wrap_by_the_columns_they_take() {
        // Japanese without spaces: two columns a character, so five to a row of ten.
        assert_eq!(fold("ファイルが見つかりません", 10), ["ファイルが", "見つかりま", "せん"]);
        // Chinese words and a path: every row within the width, nothing lost.
        let line = "无法打开 文件 /home/ana/报告.qmd 请在脚本编辑器中打开";
        let rows = fold(line, 12);
        assert!(rows.iter().all(|r| cells(r) <= 12), "{rows:?}");
        assert_eq!(rows.concat().replace(' ', ""), line.replace(' ', ""));
        // A wide character that would take the last column and one past it goes on the next row.
        assert_eq!(fold("漢字漢字", 5), ["漢字", "漢字"]);
        // A row of one column still takes one, and the wrap ends.
        assert_eq!(fold("漢字", 1), ["漢", "字"]);
        // The indentation counts in columns too: an ideographic space takes two.
        assert_eq!(fold("\u{3000}文書", 6), ["\u{3000}文書"]);
        // An emoji asked to show as a picture fills the row's last two columns, U+FE0F with
        // it; one column further, both go to the next row.
        assert_eq!(fold("12345678✅\u{fe0f}", 10), ["12345678✅\u{fe0f}"]);
        assert_eq!(fold("123456789✅\u{fe0f}", 10), ["123456789", "✅\u{fe0f}"]);
        assert_eq!(fold("abcdefghijn\u{303}", 10), ["abcdefghij", "n\u{303}"]);
    }

    #[test]
    fn a_wide_reason_scrolls_to_its_last_row() {
        // Counted in characters, the title would be one row and the reason two, and the
        // terminal would draw eight: the scroll would stop before the reason's end.
        let lines = layout("クアルト: 文書をレンダリング", "文書がありません。スクリプトエディタで開いてください。", 16);
        let rows: Vec<&str> = lines.iter().map(|(_, l)| l.as_str()).collect();
        assert_eq!(rows, ["クアルト:", "文書をレンダリン", "グ", "",
                          "文書がありません", "。スクリプトエデ", "ィタで開いてくだ", "さい。"]);
        let area = text_rows(6);
        let last = scrolled("end", 0, area).min(lines.len() - area);
        let shown: Vec<&str> = lines.iter().skip(last).take(area).map(|(_, l)| l.as_str()).collect();
        assert_eq!(shown, ["。スクリプトエデ", "ィタで開いてくだ", "さい。"]);
        assert_eq!(lines.len().saturating_sub(last + area), 0, "the foot would say rows are still below");
    }

    #[test]
    fn the_title_then_the_reason() {
        let rows = layout("Quarto: render the document", "no document to render\n\nusage: corral render", 40);
        assert_eq!(rows, [(true, "Quarto: render the document".to_string()), (false, String::new()),
                          (false, "no document to render".to_string()), (false, String::new()),
                          (false, "usage: corral render".to_string())]);
        // What the terminal would act on shows instead (a file name with an escape in it).
        let rows = layout("t", "x\x1b[2Jy.qmd", 40);
        assert_eq!(rows[2].1, "x␛[2Jy.qmd");
    }

    #[test]
    fn a_long_reason_scrolls_into_view() {
        // A narrow, short popup: the title takes two rows, and the reason is below.
        let lines = layout("Quarto: render the document in the editor", "first line of why\nsecond line\nthird line\nlast line", 30);
        let area = text_rows(6);
        assert_eq!(area, 3);
        assert!(lines.len() > area, "{lines:?}");
        let shown = |top: usize| lines.iter().skip(top).take(area).map(|(_, l)| l.as_str()).collect::<Vec<_>>();
        // End goes to the last page, and the reason's last line shows.
        let last = scrolled("end", 0, area).min(lines.len() - area);
        assert_eq!(shown(last).last(), Some(&"last line"));
        // Row by row and page by page, never above the first row.
        assert_eq!(scrolled("down", 0, area), 1);
        assert_eq!(scrolled("up", 0, area), 0);
        assert_eq!(scrolled("pgdn", 1, area), 1 + area);
        assert_eq!(scrolled("pgup", 2, area), 0);
        assert_eq!(scrolled("home", 5, area), 0);
        assert_eq!(scrolled("x", 2, area), 2);
    }

    #[test]
    fn the_foot_says_what_is_left_to_read() {
        let foot = |above, below| foot(above, below).replace("hay más arriba", "more above").replace("más abajo", "more below");
        assert!(!foot(false, 0).contains('↑') && !foot(false, 0).contains('↓'));
        assert!(foot(false, 4).starts_with("↓ 4 more below · "));
        assert!(foot(true, 0).starts_with("↑ more above · "));
        assert!(foot(true, 2).starts_with("↓ 2 more below · "));
    }

    #[test]
    fn enter_or_esc_close_it_once_it_can_be_read() {
        let early = GUARD / 2;
        assert!(!closes("enter", early), "the palette's Enter, held, would close it unread");
        assert!(!closes("esc", early));
        assert!(closes("enter", GUARD) && closes("esc", GUARD * 2));
        assert!(!closes("q", GUARD * 2) && !closes("a", GUARD * 2), "typing elsewhere doesn't close it");
        // Ctrl+C, or the terminal gone: at once.
        assert!(closes("quit", Duration::ZERO));
    }
}
