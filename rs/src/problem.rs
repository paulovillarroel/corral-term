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
use crate::term::{clip, out, visible, width, Screen};
use crate::vars::Colors;
use std::io::IsTerminal;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// A popup said it already: the error the command returns after it doesn't open another.
static SHOWN: AtomicBool = AtomicBool::new(false);

/// How long the popup ignores Enter and Esc: a key meant for the palette (its Enter, held)
/// or for the pane you were typing in doesn't close it unread.
const GUARD: Duration = Duration::from_millis(600);

/// Whether nobody reads what this command prints: herdr runs it for Corral's plugin, and
/// its stderr goes to herdr's log, or nowhere. A popup of the plugin has a terminal.
pub fn unseen() -> bool {
    std::env::var_os("HERDR_PLUGIN_ID").is_some() && !std::io::stderr().is_terminal()
}

/// Something you asked for can't be done: why, where you see it. From the plugin, in the
/// popup (and on stderr, which herdr's log keeps); elsewhere as env::notify says it.
pub fn show(title: &str, body: &str) {
    if !unseen() {
        env::notify(title, body);
        return;
    }
    eprintln!("corral: {title}: {body}");
    if !open(title, body) {
        env::toast(title, body);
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
/// its width, until Enter or Esc.
pub fn popup() -> Result<(), String> {
    let title = std::env::var("CORRAL_PROBLEM_TITLE").unwrap_or_default();
    let text = std::env::var("CORRAL_PROBLEM_TEXT").unwrap_or_default();
    let Some(scr) = Screen::enter(false) else { return Err(tr("not a terminal", "no hay una terminal").into()) };
    let opened = Instant::now();
    let mut drawn = (0, 0);
    loop {
        let size = scr.size();
        if size != drawn {
            drawn = size;
            draw(&Colors::load(), size, &title, &text);
        }
        let Some(key) = scr.key(500) else { continue };
        if closes(&key, opened.elapsed()) {
            return Ok(());
        }
    }
}

/// Enter or Esc close the popup once its guard is over; Ctrl+C, or its terminal going
/// away, at once.
fn closes(key: &str, open_for: Duration) -> bool {
    key == "quit" || (matches!(key, "enter" | "esc") && open_for >= GUARD)
}

fn draw(c: &Colors, (cols, rows): (usize, usize), title: &str, text: &str) {
    let w = cols.saturating_sub(4).max(10);
    let lines = layout(title, text, w);
    // From the second row to the one above the blank row over the footer.
    let area = rows.saturating_sub(3).max(1);
    let mut f = String::from("\x1b[2J");
    for (i, (heading, line)) in lines.iter().take(area).enumerate() {
        let line = if i + 1 == area && lines.len() > area { "…" } else { line.as_str() };
        let style = if *heading { format!("\x1b[1m{}", c.accent) } else { c.text.clone() };
        f += &format!("\x1b[{};3H{style}{line}\x1b[0m", 2 + i);
    }
    let foot = tr("Enter or Esc close this window", "Enter o Esc cierran esta ventana");
    f += &format!("\x1b[{rows};3H{}{}\x1b[0m", c.muted, clip(foot, w));
    out(&f);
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

/// One line wrapped at word boundaries to `width`, keeping its indentation on each row;
/// a word longer than a row is cut.
fn fold(line: &str, cols: usize) -> Vec<String> {
    let indent = &line[..line.len() - line.trim_start().len()];
    let room = cols.saturating_sub(width(indent)).max(1);
    let mut rows: Vec<String> = Vec::new();
    let mut row: Vec<char> = Vec::new();
    for word in line.split_whitespace() {
        let mut word: Vec<char> = word.chars().collect();
        loop {
            let need = word.len() + usize::from(!row.is_empty());
            if row.len() + need <= room {
                if !row.is_empty() {
                    row.push(' ');
                }
                row.append(&mut word);
                break;
            }
            if !row.is_empty() {
                rows.push(std::mem::take(&mut row).into_iter().collect());
                continue;
            }
            // Longer than a whole row: as much as fits, the rest on the next.
            let rest = word.split_off(room.min(word.len()));
            rows.push(word.into_iter().collect());
            word = rest;
            if word.is_empty() {
                break;
            }
        }
    }
    if !row.is_empty() || rows.is_empty() {
        rows.push(row.into_iter().collect());
    }
    rows.into_iter().map(|r| format!("{indent}{r}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_wrap_at_words_and_keep_their_indent() {
        let rows = fold("no document to render: open it in the script editor", 20);
        assert_eq!(rows, ["no document to", "render: open it in", "the script editor"]);
        assert!(rows.iter().all(|r| width(r) <= 20));
        // A path longer than a row is cut; the indentation of a listed file stays.
        assert_eq!(fold("  /home/ana/checkpoints/abcdef", 12), ["  /home/ana/", "  checkpoint", "  s/abcdef"]);
        assert_eq!(fold("", 10), [""]);
        assert_eq!(fold("año ñandú", 5), ["año", "ñandú"]);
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
