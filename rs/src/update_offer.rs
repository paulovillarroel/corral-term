//! The offer to update: once the daily check has found a newer Corral, opening the
//! workspace offers to install it, in a popup, once a week at most. It says what the
//! version brings when the check could read it. Enter installs it right there, as
//! `corral update` does; Esc leaves it for a week. The foot of the variables pane and the
//! palette keep saying that a newer version is out.
//!
//! `corral config update_check quiet` keeps those notices and drops the popup, `off` drops
//! all of them, and the sensitive profile never shows it. A Corral installed from a copy
//! of the repository is updated there, with git, so it isn't offered either.
//!
//! It reads files on your disk and asks nobody: what the daily check found
//! (update-check.json, with the newer version's summary line) and when the offer last
//! showed (update-offer.json).

use crate::env;
use crate::i18n::tr;
use crate::json::obj;
use crate::term::{clip, out, Screen};
use crate::vars::Colors;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// How long Esc leaves the offer for.
const EVERY: u64 = 7 * 24 * 60 * 60;

/// The popup opens by itself, maybe while you type in another pane: Enter and Esc count
/// only this long after it showed up and after the last other key, so a line meant for
/// the agent never installs anything.
const GUARD: Duration = Duration::from_secs(1);

/// Whether a key answers the popup: it came GUARD after it opened and after the key before.
fn settled(since_open: Duration, since_last_key: Duration) -> bool {
    since_open >= GUARD && since_last_key >= GUARD
}

fn state() -> PathBuf {
    env::state_dir().join("update-offer.json")
}

/// This helper's turn to open the offer: the first to make the claim for this offer and
/// this day. Its name comes from when the offer last showed (`offered`, which every helper
/// read before the popup wrote a new one), so two layouts opened at once make the same
/// name and only one makes it: no claim from another week is ever taken over. A popup that
/// never drew leaves its claim, and the next day tries again. Older claims go.
fn claim(dir: &Path, offered: Option<f64>, day: u64) -> Option<PathBuf> {
    let mark = dir.join(format!("update-offer-claim-{}-{day}", offered.map_or(0, |t| t.max(0.0) as u64)));
    crate::install::make_mark(dir, "update-offer-claim-", &mark).then_some(mark)
}

/// Whether to offer a newer version: update_check on (quiet and off say so without the
/// popup, or not at all), a published package, and a week since the offer last showed, or
/// never, or a clock that went back.
fn due_with(setting: Option<&str>, newer: bool, published: bool, offered: Option<f64>, now: u64) -> bool {
    if matches!(setting, Some("quiet" | "off")) || !newer || !published {
        return false;
    }
    match offered {
        Some(t) if t >= 0.0 && (t as u64) <= now => now - t as u64 >= EVERY,
        _ => true,
    }
}

/// When the offer last showed, from its file.
fn last_offered() -> Option<f64> {
    env::read_json(&state()).get("offered").num()
}

/// Whether the offer is due, opening the workspace in `folder`, given when it last showed.
/// Not while what's new is due: that popup opens first, and this one waits for another
/// opening.
fn due(folder: Option<&Path>, offered: Option<f64>) -> bool {
    if crate::install::newer_version().is_none() || crate::profile::local_only(folder) || crate::news::due_now() {
        return false;
    }
    let setting = env::config().get("update_check").str().map(String::from);
    due_with(setting.as_deref(), true, crate::install::published(), offered, crate::install::now_secs())
}

/// Opening the workspace in `folder` calls this: when the offer is due, it starts `corral
/// _update-offer-due` without waiting for it, so the layout never waits for the popup.
pub fn show_when_due(folder: &Path) {
    if !due(Some(folder), last_offered()) {
        return;
    }
    let Ok(exe) = std::env::current_exe() else { return };
    use std::os::unix::process::CommandExt;
    let _ = std::process::Command::new(exe).arg("_update-offer-due").arg(std::process::id().to_string()).arg(folder)
        .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null())
        .process_group(0).spawn();
}

/// `corral _update-offer-due PID FOLDER`: once the layout (PID) has arranged its panes,
/// open the offer, if it is still due and no other layout opened at the same time did.
pub fn run_due(args: &[String]) -> Result<(), String> {
    crate::news::after_layout(args.first());
    let folder = args.get(1).map(PathBuf::from);
    let offered = last_offered();
    if !due(folder.as_deref(), offered) {
        return Ok(());
    }
    let Some(claim) = claim(&env::state_dir(), offered, crate::install::now_secs() / 86_400) else { return Ok(()) };
    let opened = crate::vars::open_popup("update-offer", &[]);
    // Not opened (another popup was up): the next layout tries.
    if opened.is_err() {
        let _ = std::fs::remove_file(&claim);
    }
    opened
}

/// Shown: Esc, or closing the popup any other way, leaves it for a week.
fn mark_offered(version: &str) {
    let v = obj(vec![("offered", (crate::install::now_secs() as f64).into()), ("version", version.into())]);
    let _ = env::write_private(&state(), v.to_json().as_bytes());
}

/// The popup's lines, `width` columns wide: the title, what the version brings, and the keys.
fn lines(newer: &str, have: &str, summary: Option<&str>, width: usize) -> Vec<(Kind, String)> {
    let mut rows = vec![(Kind::Title, trf!("Corral {newer} is out · you have {have}", "Salió Corral {newer} · tienes la {have}")), (Kind::Text, String::new())];
    if let Some(s) = summary.filter(|s| !s.trim().is_empty()) {
        rows.extend(crate::problem::fold(s, width).into_iter().map(|l| (Kind::Text, l)));
        rows.push((Kind::Text, String::new()));
    }
    rows.push((Kind::Key, tr("Enter  install it now", "Enter  instalarla ahora").to_string()));
    rows.push((Kind::Key, tr("Esc    later: offered again in a week", "Esc    después: vuelve en una semana").to_string()));
    rows
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Title,
    Text,
    Key,
}

/// `corral _update-offer`: the offer, until Enter installs the newer version (with `corral
/// update`, in this popup) or Esc closes it.
pub fn popup() -> Result<(), String> {
    // Installed since (from the palette, say): nothing to offer.
    let Some(newer) = crate::install::newer_version() else { return Ok(()) };
    let have = crate::install::installed_version();
    let summary = crate::install::newer_summary(&newer);
    let Some(scr) = Screen::enter(false) else { return Err(tr("not a terminal", "no hay una terminal").into()) };
    let (mut drawn, mut marked) = ((0, 0), false);
    let (opened, mut last_key) = (Instant::now(), Instant::now() - GUARD);
    let install = loop {
        let (cols, rows) = scr.size();
        if drawn != (cols, rows) {
            drawn = (cols, rows);
            let w = cols.saturating_sub(4).max(20);
            let c = Colors::load();
            let all = lines(&newer, &have, summary.as_deref(), w);
            // The foot at the bottom, wrapped in a narrow popup rather than cut.
            let foot = crate::problem::fold(tr("Without this popup: corral config update_check quiet",
                                               "Sin esta ventana: corral config update_check quiet"), w);
            // What doesn't fit gives way from the end of the summary: the keys always show.
            let room = rows.saturating_sub(foot.len() + 2).max(1);
            let keys = all.iter().filter(|(k, _)| *k == Kind::Key).count();
            let mut shown: Vec<&(Kind, String)> = all.iter().filter(|(k, _)| *k != Kind::Key).take(room.saturating_sub(keys)).collect();
            shown.extend(all.iter().filter(|(k, _)| *k == Kind::Key));
            let mut f = String::from("\x1b[2J");
            for (i, (kind, text)) in shown.iter().enumerate() {
                let color = match kind {
                    Kind::Title => format!("\x1b[1m{}", c.accent),
                    Kind::Text => c.text.clone(),
                    Kind::Key => c.muted.clone(),
                };
                f += &format!("\x1b[{};3H{color}{}\x1b[0m", 1 + i, clip(text, w));
            }
            for (i, line) in foot.iter().enumerate() {
                f += &format!("\x1b[{};3H{}{}\x1b[0m", (rows + 1).saturating_sub(foot.len()) + i, c.muted, clip(line, w));
            }
            out(&f);
            // Shown: not again for a week, however it closes.
            if !marked {
                mark_offered(&newer);
                marked = true;
            }
        }
        let Some(key) = scr.key(500) else { continue };
        let answer = match key.as_str() {
            "enter" => Some(true),
            "esc" | "q" => Some(false),
            // The terminal went away: closed, as with Esc.
            "quit" => break false,
            _ => None,
        };
        let (now, last) = (Instant::now(), std::mem::replace(&mut last_key, Instant::now()));
        if let Some(install) = answer.filter(|_| settled(now - opened, now - last)) {
            break install;
        }
    };
    drop(scr);
    if install {
        return crate::install::cmd_update(&[], true);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: u64 = 24 * 60 * 60;

    /// A newer published version is offered at once, then not again for a week; quiet,
    /// off, a copy of the repository and no newer version never see it.
    #[test]
    fn the_offer_comes_once_a_week_and_only_when_asked_for() {
        let now = 100 * DAY;
        assert!(due_with(None, true, true, None, now), "never offered: now");
        assert!(due_with(Some("on"), true, true, None, now));
        assert!(!due_with(None, true, true, Some((now - DAY) as f64), now), "a day after the last offer");
        assert!(!due_with(None, true, true, Some((now - 7 * DAY + 1) as f64), now), "not yet a week");
        assert!(due_with(None, true, true, Some((now - 7 * DAY) as f64), now), "a week after");
        assert!(due_with(None, true, true, Some((now + DAY) as f64), now), "a clock that went back");
        assert!(!due_with(Some("quiet"), true, true, None, now), "quiet tells without the popup");
        assert!(!due_with(Some("off"), true, true, None, now));
        assert!(!due_with(None, false, true, None, now), "nothing newer");
        assert!(!due_with(None, true, false, None, now), "from a copy of the repository: git updates it");
    }

    /// Two helpers for the same offer make the same claim, and only one gets it, even with
    /// a claim from last week still there; the next week's claim, or the next day's after a
    /// popup that never drew, is a new name, and older claims go.
    #[test]
    fn one_helper_opens_each_offer() {
        let dir = std::env::temp_dir().join(format!("corral-offer-claim-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let claim_in = |offered: Option<f64>, day: u64| claim(&dir, offered, day).is_some();
        assert!(claim_in(Some(1_000.0), 10), "last week's offer");
        assert!(claim_in(Some(2_000.0), 17), "this week's: last week's claim doesn't stand in the way");
        assert!(!claim_in(Some(2_000.0), 17), "a second helper for the same offer");
        assert!(claim_in(Some(2_000.0), 18), "the next day, after a popup that never drew");
        let left: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(left, ["update-offer-claim-2000-18"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A key counts a second after the popup opened and after the key before it: Enter
    /// typed for the agent's pane, as the popup shows up or mid-sentence, installs nothing.
    #[test]
    fn keys_typed_for_another_pane_dont_answer() {
        let s = Duration::from_secs;
        assert!(settled(s(2), s(5)), "a key after a pause");
        assert!(!settled(Duration::from_millis(300), s(5)), "as the popup shows up");
        assert!(!settled(s(10), Duration::from_millis(150)), "right after another key: still typing");
        assert!(settled(GUARD, GUARD));
    }

    /// The popup says which version is out and which you have, what it brings, wrapped
    /// at words, and the two keys.
    #[test]
    fn the_offer_says_what_comes_and_how_to_get_it() {
        let rows = lines("0.4.3", "0.4.2", Some("Plots in color, and a console that starts faster than before."), 30);
        assert_eq!(rows[0].0, Kind::Title);
        assert!(rows[0].1.contains("0.4.3") && rows[0].1.contains("0.4.2"), "{:?}", rows[0]);
        let text: Vec<&str> = rows.iter().filter(|(k, _)| *k == Kind::Text).map(|(_, t)| t.as_str()).filter(|t| !t.is_empty()).collect();
        assert!(text.len() > 1 && text.iter().all(|t| t.chars().count() <= 30), "{text:?}");
        assert_eq!(text.join(" "), "Plots in color, and a console that starts faster than before.");
        let keys: Vec<&str> = rows.iter().filter(|(k, _)| *k == Kind::Key).map(|(_, t)| t.as_str()).collect();
        assert!(keys.len() == 2 && keys[0].starts_with("Enter") && keys[1].starts_with("Esc"), "{keys:?}");
        // Without a summary: the title and the keys.
        let bare = lines("0.4.3", "0.4.2", None, 60);
        assert_eq!(bare.iter().filter(|(k, t)| *k == Kind::Text && !t.is_empty()).count(), 0, "{bare:?}");
    }
}
