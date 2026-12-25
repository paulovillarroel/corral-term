//! What `corral run` has going, where you can see it: the palette's window with the jobs
//! (`corral _jobs`), and what one prints, as it comes, in a pane that stays next to your
//! work (`corral _job-output`, which `corral jobs show ID --split` and Enter in the window
//! open) or in the terminal (`corral jobs show ID`).
//!
//! It only reads what each job leaves in its folder (crate::jobs): closing the window or
//! the pane never stops a job. There is one pane per workspace, and another job's output
//! takes its place.

use crate::env;
use crate::herdr;
use crate::i18n::tr;
use crate::jobs;
use crate::json::Value;
use crate::layout;
use crate::term::{clip, clip_cells, out, Screen, TextOnly};
use crate::vars::Colors;
use std::io::{IsTerminal, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The pane's label.
pub const LABEL: &str = "corral:job";
/// How much of its height the pane it opens under keeps.
const KEEPS: f64 = 0.65;
/// The most a terminal gets of what a job printed before you looked, in bytes: its end.
const BEFORE_MOST: u64 = 1 << 20;
/// How much of a job's command its pane is headed with, in columns.
const HEAD_MOST: usize = 160;
const RESET: &str = "\x1b[0m";
const BOLD: &str = "\x1b[1m";

// ---- the window

struct Row {
    dir: PathBuf,
    job: Value,
    state: &'static str,
}

impl Row {
    fn id(&self) -> &str {
        self.job.get("id").str().unwrap_or("")
    }

    fn goes_on(&self) -> bool {
        goes_on(&self.dir, &self.job, self.state)
    }
}

/// Whether a job hasn't ended: there is more to come from it, and something to stop.
fn goes_on(jdir: &Path, job: &Value, state: &str) -> bool {
    matches!(state, "running" | "waiting") || state == "lost" && jobs::lost_but_running(jdir, job)
}

/// The jobs as the window lists them: the ones that run or wait first, and the last one
/// asked for at the top of each group.
fn listed(all: Vec<(PathBuf, Value)>) -> Vec<Row> {
    let mut rows: Vec<Row> = all.into_iter().rev().map(|(dir, job)| Row { state: jobs::state_of(&dir, &job), dir, job }).collect();
    rows.sort_by_key(|r| !matches!(r.state, "running" | "waiting"));
    rows
}

/// What the window's last lines say.
enum Foot<'a> {
    /// The job selected, and the keys.
    Job,
    /// Whether to stop it.
    Asking,
    /// How the last thing you asked for went.
    Said(&'a str),
}

fn draw(c: &Colors, (cols, height): (usize, usize), rows: &[Row], sel: usize, foot: &Foot) -> String {
    let mut f = String::from("\x1b[H\x1b[2J");
    f += &format!("\x1b[1;3H{BOLD}{}{}{RESET}  {}{}{RESET}", c.text, tr("Jobs", "Trabajos"), c.dim,
                  clip(tr("what corral run runs apart from your console, in the last day", "lo que corral run corre aparte de tu consola, en el último día"), cols.saturating_sub(16)));
    f += &format!("\x1b[2;1H{}{}{RESET}", c.dim, "─".repeat(cols));
    if rows.is_empty() {
        f += &format!("\x1b[4;3H{}{}{RESET}", c.muted, clip(tr("No jobs in the last day. corral run SCRIPT starts one.", "No hay trabajos en el último día. corral run SCRIPT inicia uno."), cols.saturating_sub(4)));
        f += &format!("\x1b[{height};2H{}{}{RESET}", c.dim, tr("Esc close", "Esc cerrar"));
        return f;
    }
    // Two lines on top, and four at the bottom: a gap, two about the one selected, the keys.
    let area = height.saturating_sub(6).max(1);
    let top = (sel + 1).saturating_sub(area);
    for (n, r) in rows.iter().enumerate().skip(top).take(area) {
        let y = 3 + n - top;
        let (bg, mark) = if n == sel { (c.sel_bg.as_str(), format!("{}▸{RESET}{}", c.accent, c.sel_bg)) } else { ("", " ".into()) };
        let color = match r.state { "running" => &c.accent, "waiting" => &c.blue, "error" | "lost" => &c.violet, _ => &c.muted };
        let took = jobs::seconds_of(&r.job, r.state).map(jobs::lasted).unwrap_or_default();
        // The marks, the state (10), the time (12) and the language (6), with their gaps.
        // What it wrote and kept takes half of the rest at most: what it ran comes first.
        let room = cols.saturating_sub(38);
        let files = clip_cells(&(jobs::files_of(&r.job) + &crate::kept::after(&r.dir, &r.job)), room / 2);
        let room = room.saturating_sub(crate::term::cells(&files));
        f += &format!("\x1b[{y};1H{bg}\x1b[2K {mark} {color}{:<10}{}{took:>12}  {:<6}  {}{}{}{files}{RESET}",
                      jobs::state_words(r.state), c.muted, jobs::lang_of(&r.job), c.text, clip_cells(&jobs::what_of(&r.job), room), c.muted);
    }
    let Some(r) = rows.get(sel) else { return f };
    let mut line = |up: usize, color: &str, text: &str| f += &format!("\x1b[{};3H{color}{}{RESET}", height.saturating_sub(up), clip_cells(text, cols.saturating_sub(4)));
    let hint = match foot {
        Foot::Asking => {
            line(2, &c.text, &trf!("Stop {}?", "¿Detener {}?", jobs::what_of(&r.job)));
            line(1, &c.muted, tr("What it already wrote stays as it is.", "Lo que ya escribió queda como está."));
            tr("Enter stop it · Esc cancel", "Enter detenerlo · Esc cancelar")
        }
        _ => {
            match foot {
                Foot::Said(s) => line(2, &c.accent, &crate::audit::one_line(s)),
                // Why it never ran, when it didn't; else what it was for.
                _ => line(2, &c.text, &crate::audit::one_line(r.job.get("why").str().or(r.job.get("purpose").str()).unwrap_or(""))),
            }
            let by = if r.job.get("agent") == &Value::Bool(true) { tr("an agent's", "de un agente") } else { tr("yours", "tuyo") };
            line(1, &c.muted, &format!("{} · {by} · {}", crate::audit::one_line(&crate::profile::short(Path::new(r.job.get("cwd").str().unwrap_or("")))), r.id()));
            if r.goes_on() {
                tr("↑↓ select · Enter its output, in a pane · x stop it · Esc close", "↑↓ elegir · Enter su salida, en un panel · x detenerlo · Esc cerrar")
            } else {
                tr("↑↓ select · Enter its output, in a pane · Esc close", "↑↓ elegir · Enter su salida, en un panel · Esc cerrar")
            }
        }
    };
    f += &format!("\x1b[{height};2H{}{}{RESET}", c.dim, clip(hint, cols.saturating_sub(2)));
    f
}

/// `corral _jobs`: the palette's window.
pub fn popup() -> Result<(), String> {
    // Yours alone: it stops any job, and an agent stops only the ones its pane started.
    if crate::theme::agent_caller() {
        return Err(tr("corral _jobs is the palette's window; an agent runs corral jobs", "corral _jobs es la ventana de la paleta; un agente usa corral jobs").into());
    }
    let Some(scr) = Screen::enter(false) else { return Err(tr("not a terminal", "no hay una terminal").into()) };
    let c = Colors::load();
    // The one selected, by its id: the list changes under it as jobs start and end.
    let mut chosen = String::new();
    let (mut asking, mut said, mut shown) = (false, String::new(), String::new());
    loop {
        let rows = listed(jobs::all(&jobs::dir()));
        let sel = rows.iter().position(|r| r.id() == chosen).unwrap_or(0);
        chosen = rows.get(sel).map(|r| r.id().to_string()).unwrap_or_default();
        let foot = if asking { Foot::Asking } else if said.is_empty() { Foot::Job } else { Foot::Said(&said) };
        let frame = draw(&c, scr.size(), &rows, sel, &foot);
        if frame != shown {
            out(&frame);
            shown = frame;
        }
        let Some(k) = scr.key(1000) else { continue };
        said.clear();
        let go = |n: usize| rows.get(n.min(rows.len().saturating_sub(1))).map(|r| r.id().to_string()).unwrap_or_default();
        match (k.as_str(), rows.get(sel)) {
            ("quit", _) => return Ok(()),
            ("enter", Some(r)) if asking => {
                asking = false;
                // It can take the seconds a script has to end by itself.
                out(&draw(&c, scr.size(), &rows, sel, &Foot::Said(tr("Stopping it…", "Deteniéndolo…"))));
                said = jobs::stop_job(&r.dir, &r.job, false).unwrap_or_else(|e| e);
                shown.clear();
            }
            _ if asking => asking = false,
            ("esc" | "q", _) => return Ok(()),
            ("up", _) => chosen = go(sel.saturating_sub(1)),
            ("down", _) => chosen = go(sel + 1),
            ("pgup", _) => chosen = go(sel.saturating_sub(10)),
            ("pgdn", _) => chosen = go(sel + 10),
            ("home", _) => chosen = go(0),
            ("end", _) => chosen = go(usize::MAX),
            ("x", Some(r)) if r.goes_on() => asking = true,
            ("enter", Some(r)) => match split(r.id()) {
                Ok(()) => return Ok(()),
                Err(e) => said = e,
            },
            _ => {}
        }
    }
}

// ---- its output

/// A pane with what the job `id` prints, under the one that has the layout's left column;
/// without a layout, under the one you are in. The focus stays where it was.
pub fn split(id: &str) -> Result<(), String> {
    let none = || tr("a pane needs herdr: corral jobs show prints it here", "un panel necesita herdr: corral jobs show lo muestra aquí").to_string();
    let ws = env::current_workspace().ok_or_else(none)?;
    let panes = herdr::panes(Some(&ws))?;
    if let Some(old) = herdr::labeled(&panes, LABEL) {
        herdr::cli(&["pane", "close", herdr::pane_id(old)])?;
    }
    let under = match layout::tall_pane(&ws)? {
        Some(p) => p,
        None => {
            let yours: Vec<&Value> = panes.iter().filter(|p| p.get("label").str() != Some(LABEL)).collect();
            let here = env::current_pane();
            // Asked from a workspace that isn't in view, none of its panes has the focus.
            yours.iter().find(|p| here.as_deref() == Some(herdr::pane_id(p)))
                .or_else(|| yours.iter().find(|p| p.get("focused") == &Value::Bool(true))).or(yours.first())
                .map(|p| herdr::pane_id(p).to_string()).ok_or_else(none)?
        }
    };
    let new = herdr::split(&under, "down", Some(KEEPS), None)?;
    herdr::rename(&new, LABEL)?;
    // In the shell's place: the pane goes when this ends.
    herdr::start(&new, &format!("exec {} _job-output {}", crate::console::program(), env::sh_quote(id)))
}

/// `corral _job-output ID`, in its pane: what the job is, what it prints, how it ended.
pub fn pane(args: &[String]) -> Result<(), String> {
    let id = args.first().filter(|i| !i.contains('/') && !i.starts_with('.')).ok_or("corral _job-output ID")?;
    let jdir = jobs::dir().join(id);
    let job = env::read_json(&jdir.join("job.json"));
    jobs::not_for_agents(&job);
    let c = Colors::load();
    out(&format!("\x1b[H\x1b[2J{BOLD}{}{}{RESET}{}  {}{RESET}\n", c.text, clip_cells(&jobs::what_of(&job), HEAD_MOST), c.muted, jobs::lang_of(&job)));
    if let Some(p) = job.get("purpose").str() {
        out(&format!("{}{}{RESET}\n", c.muted, crate::audit::one_line(p)));
    }
    if goes_on(&jdir, &job, jobs::state_of(&jdir, &job)) {
        out(&format!("{}{}{RESET}\n", c.dim, tr("Ctrl+C closes this pane; the job goes on", "Ctrl+C cierra este panel; el trabajo sigue")));
    }
    out("\n");
    follow(&jdir);
    out(&format!("{}{}{RESET}", c.dim, tr("Enter closes this pane", "Enter cierra este panel")));
    crate::term::forget_typed();
    let _ = std::io::stdin().read_line(&mut String::new());
    Ok(())
}

/// A job's log from its start, or from the last BEFORE_MOST bytes, at the start of a line,
/// when a terminal is to show a longer one.
fn from_its_end(file: PathBuf, terminal: bool) -> jobs::Tail {
    let len = file.metadata().map_or(0, |m| m.len());
    let mut at = 0;
    if terminal && len > BEFORE_MOST {
        at = len - BEFORE_MOST;
        let mut some = Vec::new();
        if let Ok(mut f) = std::fs::File::open(&file) {
            let _ = f.seek(SeekFrom::Start(at)).and_then(|_| f.take(1 << 16).read_to_end(&mut some));
        }
        at += some.iter().position(|b| *b == b'\n').map_or(0, |n| n as u64 + 1);
        eprintln!("[corral] {}", trf!("it printed more before this: {}", "imprimió más antes de esto: {}", file.display()));
    }
    jobs::Tail { file, at }
}

/// What a job prints, as it comes, until it ends; then how it went.
pub fn follow(jdir: &Path) {
    // Each on its own: `2>errors.log` leaves only the other in the terminal.
    let (out_seen, err_seen) = (std::io::stdout().is_terminal(), std::io::stderr().is_terminal());
    let (mut from_out, mut from_err) = (from_its_end(jdir.join("out.log"), out_seen), from_its_end(jdir.join("err.log"), err_seen));
    // A terminal gets text and colors; a file or another program, what the job printed.
    let to = |stream: Box<dyn Write>, terminal: bool| -> Box<dyn Write> { if terminal { Box::new(TextOnly::new(stream)) } else { stream } };
    let (mut to_out, mut to_err) = (to(Box::new(std::io::stdout()), out_seen), to(Box::new(std::io::stderr()), err_seen));
    let mut told = false;
    let (job, state) = loop {
        // Looked at before its output is copied: what it wrote last is there then.
        let read = || {
            let job = env::read_json(&jdir.join("job.json"));
            let state = jobs::state_of(jdir, &job);
            (job, state)
        };
        // One that ended between reading its record and asking who watches it looks lost:
        // its record says how it ended by then.
        let (job, state) = match read() {
            (_, "lost") => read(),
            got => got,
        };
        let more = goes_on(jdir, &job, state);
        from_out.copy(&mut to_out);
        from_err.copy(&mut to_err);
        if !more {
            break (job, state);
        }
        if state == "waiting" && !told {
            told = true;
            eprintln!("[corral] {}", tr("it waits for its turn: others are running", "espera su turno: hay otros corriendo"));
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    eprintln!("[corral] {}{}", ending(&job, state), crate::kept::after(jdir, &job));
}

/// How a job went, in a line.
fn ending(job: &Value, state: &str) -> String {
    let took = job.get("seconds").num().map(|s| format!(" · {}", jobs::lasted(s))).unwrap_or_default();
    let how = match (state, job.get("exit").num()) {
        ("not run", _) => return format!("{}: {}", jobs::state_words(state), crate::audit::one_line(job.get("why").str().unwrap_or("?"))),
        ("lost", _) => return tr("whoever watched this job ended before it did, so how it ended isn't known", "quien vigilaba este trabajo terminó antes que él, así que no se sabe cómo terminó").into(),
        ("error", Some(n)) => trf!("error (exit code {n})", "error (código de salida {n})"),
        _ => jobs::state_words(state).to_string(),
    };
    format!("{how}{took}{}", jobs::files_of(job))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(json: &str, state: &'static str) -> Row {
        Row { dir: PathBuf::from("/nowhere"), job: crate::json::parse(json).unwrap(), state }
    }

    /// What the window shows, without its colors: a line for each `ESC [ row ; col H`.
    fn seen(rows: &[Row], sel: usize, size: (usize, usize), foot: &Foot) -> Vec<String> {
        draw(&Colors::load(), size, rows, sel, foot).split("\x1b[").skip(1).fold(vec![String::new()], |mut lines, piece| {
            let end = piece.find(|c: char| c.is_ascii_alphabetic()).unwrap();
            if piece.as_bytes()[end] == b'H' {
                lines.push(String::new());
            }
            lines.last_mut().unwrap().push_str(&piece[end + 1..]);
            lines
        })
    }

    /// Each job is a line that fits, a script's text can't write to the terminal, and the
    /// one selected stays in view, with what it was for or why it never ran.
    #[test]
    fn the_window_lists_the_jobs() {
        let mut rows = vec![
            row(r#"{"id":"1","lang":"r","command":"corral run scripts/maps.R 2026","purpose":"Draws the maps","agent":true,"cwd":"/p","files":2,"seconds":75}"#, "ok"),
            row(r#"{"id":"2","lang":"python","command":"x = 1\nprint('\u001b[2J')","why":"the script changed","cwd":"/p"}"#, "not run"),
        ];
        let lines = seen(&rows, 0, (90, 20), &Foot::Job).join("\n");
        assert!(lines.contains("1 min 15 s  R       scripts/maps.R 2026 ·") && lines.contains("Draws the maps") && lines.contains("/p · "), "{lines}");
        assert!(lines.contains("x = 1 ⏎ print('␛[2J')") && !lines.contains("the script changed"), "{lines}");
        assert!(seen(&rows, 1, (90, 20), &Foot::Job).join("\n").contains("the script changed"));
        rows.extend((3..40).map(|n| row(&format!(r#"{{"id":"{n}","lang":"r","command":"corral run {n}-{}.R","files":12}}"#, "long".repeat(40)), "ok")));
        let lines = seen(&rows, 38, (60, 12), &Foot::Job);
        assert!(lines.iter().all(|l| crate::term::cells(l) <= 60), "{lines:#?}");
        assert!(lines.iter().any(|l| l.contains("39-long")) && !lines.iter().any(|l| l.contains("maps.R")), "{lines:#?}");
        let wide = [row(&format!(r#"{{"id":"1","lang":"r","command":"corral run {}.R","files":2}}"#, "報".repeat(30)), "ok")];
        let lines = seen(&wide, 0, (60, 12), &Foot::Job);
        assert!(lines.iter().all(|l| crate::term::cells(l) <= 60) && lines.iter().any(|l| l.contains("報… · 2 ")), "{lines:#?}");
        // With a name as long as they come, in letters two cells wide.
        let kept = crate::testdir::Gone::empty(std::env::temp_dir().join(format!("corral-jobs-kept-{}", std::process::id())));
        std::fs::create_dir_all(crate::kept::folder(&kept.0)).unwrap();
        for name in ["fit".to_string(), "報".repeat(40)] {
            let json = format!(r#"{{"id":"1","lang":"r","command":"corral run scripts/a_long_name_for_it.R","files":2,"kept":[{{"name":"{name}"}}]}}"#);
            for cols in [30, 60, 100] {
                let lines = seen(&[Row { dir: kept.0.clone(), ..row(&json, "ok") }], 0, (cols, 12), &Foot::Job);
                assert!(lines.iter().filter(|l| l.contains("R  ")).all(|l| crate::term::cells(l) <= cols.max(38)), "{cols}: {lines:#?}");
                assert!(cols < 60 || lines.iter().any(|l| l.contains("scripts/a")), "{cols}: {lines:#?}");
                assert!(cols < 100 || name != "fit" || lines.iter().any(|l| l.ends_with(" fit")), "{cols}: {lines:#?}");
            }
        }
        assert!(seen(&[], 0, (60, 12), &Foot::Job).join("\n").contains("corral run"));
    }

    /// How it went says what there is to know, and only that.
    #[test]
    fn an_ending_says_how_it_went() {
        let of = |json: &str, state| ending(&crate::json::parse(json).unwrap(), state);
        assert!(of(r#"{"exit":4,"seconds":12,"files":3}"#, "error").contains("4) · 12 s · 3 "));
        assert!(of(r#"{"exit":0,"seconds":3725}"#, "ok").ends_with(" · 1 h 2 min"));
        assert!(of(r#"{"why":"the script changed"}"#, "not run").ends_with(": the script changed"));
        assert!(of(r#"{"why":"no \u001b[2J.R"}"#, "not run").ends_with(": no ␛[2J.R"), "a file's name can't write to the terminal");
    }

    /// A terminal gets the end of a long log, from the start of a line; anything else, all.
    #[test]
    fn a_long_log_starts_near_its_end_in_a_terminal() {
        let base = crate::testdir::Gone(std::env::temp_dir().join(format!("corral-job-end-{}", std::process::id())));
        std::fs::create_dir_all(&base.0).unwrap();
        let log = base.0.join("out.log");
        std::fs::write(&log, "short\n").unwrap();
        assert_eq!(from_its_end(log.clone(), true).at, 0);
        std::fs::write(&log, "a line\n".repeat(400_000)).unwrap();
        assert_eq!(from_its_end(log.clone(), false).at, 0);
        let mut tail = from_its_end(log, true);
        let mut got = Vec::new();
        tail.copy(&mut got);
        assert!(got.starts_with(b"a line\n") && got.len() as u64 <= BEFORE_MOST && got.len() as u64 > BEFORE_MOST - 10, "{}", got.len());
    }
}
