//! The project's data files in a window (the palette's "Open a data file", `corral view`
//! without a file): the newest first, filtered as you type. Enter opens one in the table
//! viewer, and closing it comes back to the list; Ctrl+O opens it in Mirador. A workbook
//! with several sheets asks which.

use crate::audit::size_text;
use crate::env;
use crate::excel;
use crate::files::SKIP;
use crate::i18n::tr;
use crate::json::{obj, Value};
use crate::shortcuts::norm;
use crate::term::{cells, clip_cells, out, visible, Screen};
use crate::vars::Colors;
use std::collections::{HashSet, VecDeque};
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant, SystemTime};

const RESET: &str = "\x1b[0m";
const BOLD: &str = "\x1b[1m";
/// The longest the project is looked through, and the most files listed.
const BUDGET: Duration = Duration::from_millis(1500);
const MOST: usize = 5000;
/// What the viewer opens. Not .txt or .xls: one is rarely a table, the other isn't read.
const DATA: &[&str] = &["parquet", "csv", "tsv", "csv.gz", "tsv.gz", "json", "jsonl", "ndjson", "xlsx", "xlsm"];
/// JSON that sets up a tool, not data.
const NOT_DATA: &[&str] = &["package.json", "package-lock.json", "tsconfig.json", "manifest.json", "composer.json", "vercel.json", "components.json"];

struct File {
    path: PathBuf,
    /// Its path from the project, as shown.
    name: String,
    size: u64,
    changed: SystemTime,
}

/// Whether a file, by its name, is one the viewer opens. `~$` is Excel's lock.
fn is_data(name: &str) -> bool {
    let low = name.to_lowercase();
    !low.starts_with(['.', '~']) && !NOT_DATA.contains(&low.as_str())
        && DATA.iter().any(|e| low.strip_suffix(e).is_some_and(|rest| rest.len() > 1 && rest.ends_with('.')))
}

/// The project a folder is in: the nearest one up from it that has a repository or a
/// project's file, without leaving your home folder; else the folder itself.
fn project(dir: &Path) -> PathBuf {
    let home = env::home();
    let marked = |d: &Path| {
        [".git", "renv.lock", "pyproject.toml", "_quarto.yml", ".corral"].iter().any(|m| d.join(m).exists())
            || std::fs::read_dir(d).into_iter().flatten().flatten().any(|e| e.path().extension().is_some_and(|x| x == "Rproj"))
    };
    dir.ancestors().take_while(|d| *d != home && d.parent().is_some()).find(|d| marked(d)).unwrap_or(dir).to_path_buf()
}

/// The data files under `root`, the newest first, and whether that is all of them: a
/// folder too large or too slow is left where the time ran out. The nearest folders go
/// first, and links are followed (the data is often in a shared folder).
fn find(root: &Path, budget: Duration) -> (Vec<File>, bool) {
    let end = Instant::now() + budget;
    let (mut out, mut dirs, mut been, mut whole) = (Vec::new(), VecDeque::from([root.to_path_buf()]), HashSet::new(), true);
    'all: while let Some(dir) = dirs.pop_front() {
        // Once each, however it is linked; and not a cache that says it is one (Cargo's target).
        if !std::fs::canonicalize(&dir).is_ok_and(|real| been.insert(real)) || dir.join("CACHEDIR.TAG").exists() {
            continue;
        }
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            if out.len() >= MOST || Instant::now() >= end {
                whole = false;
                break 'all;
            }
            let (path, name) = (entry.path(), entry.file_name().to_string_lossy().into_owned());
            let Ok(kind) = entry.file_type() else { continue };
            // Asking what a link points to only when it could be of use.
            let folder = kind.is_dir() || kind.is_symlink() && !is_data(&name) && path.is_dir();
            if folder {
                if !name.starts_with('.') && !SKIP.contains(&name.as_str()) {
                    dirs.push_back(path);
                }
            } else if is_data(&name) {
                let Ok(meta) = std::fs::metadata(&path) else { continue };
                if meta.is_file() {
                    let name = visible(&path.strip_prefix(root).unwrap_or(&path).to_string_lossy(), true).0;
                    out.push(File { path, name, size: meta.len(), changed: meta.modified().unwrap_or(SystemTime::UNIX_EPOCH) });
                }
            }
        }
    }
    out.sort_by(|a, b| b.changed.cmp(&a.changed).then_with(|| a.name.cmp(&b.name)));
    (out, whole)
}

/// How long ago, short: 5 min, 3 h, 12 d.
fn ago(t: SystemTime) -> String {
    let s = t.elapsed().map_or(0, |d| d.as_secs());
    match s {
        0..=3599 => format!("{} min", s / 60),
        3600..=86_399 => format!("{} h", s / 3600),
        _ => format!("{} d", s / 86_400),
    }
}

/// What the list has now: the files, or the sheets of one.
struct List {
    title: String,
    under: String,
    /// Each row: what it says, and what goes at its right.
    rows: Vec<(String, String)>,
    empty: String,
    keys: &'static str,
}

fn draw(c: &Colors, (cols, height): (usize, usize), l: &List, shown: &[usize], q: &str, sel: usize, said: &str) -> String {
    let mut f = String::from("\x1b[H\x1b[2J");
    f += &format!("\x1b[1;3H{BOLD}{}{}{RESET}  {}{}{RESET}", c.text, l.title, c.dim, clip_cells(&l.under, cols.saturating_sub(cells(&l.title) + 8)));
    let count = if q.is_empty() { l.rows.len().to_string() } else { trf!("{} of {}", "{} de {}", shown.len(), l.rows.len()) };
    f += &format!("\x1b[2;3H{}❯ {}{}{RESET}", c.accent, c.text, clip_cells(q, cols.saturating_sub(cells(&count) + 10)));
    f += &format!("\x1b[2;{}H{}{count}{RESET}", cols.saturating_sub(cells(&count) + 1).max(1), c.dim);
    f += &format!("\x1b[3;1H{}{}{RESET}", c.dim, "─".repeat(cols));
    if shown.is_empty() {
        let text = if l.rows.is_empty() { l.empty.as_str() } else { tr("None has those words", "Ninguno tiene esas palabras") };
        f += &format!("\x1b[5;3H{}{}{RESET}", c.muted, clip_cells(text, cols.saturating_sub(4)));
    }
    let area = height.saturating_sub(6).max(1);
    let top = (sel + 1).saturating_sub(area);
    for (n, &i) in shown.iter().enumerate().skip(top).take(area) {
        let (name, right) = &l.rows[i];
        let (bg, mark) = if n == sel { (c.sel_bg.as_str(), format!("{}▸{RESET}{}", c.accent, c.sel_bg)) } else { ("", " ".into()) };
        let room = cols.saturating_sub(cells(right) + 7);
        // The end of a path says more than its start: the folders give way to the name.
        let name = if cells(name) <= room { name.clone() } else {
            let mut tail: Vec<char> = Vec::new();
            for ch in name.chars().rev() {
                tail.push(ch);
                if cells(&tail.iter().collect::<String>()) >= room {
                    tail.pop();
                    break;
                }
            }
            format!("…{}", tail.into_iter().rev().collect::<String>())
        };
        let (folder, file) = name.rsplit_once('/').map_or(("", name.as_str()), |(d, _)| name.split_at(d.len() + 1));
        let gap = " ".repeat(room.saturating_sub(cells(&name)) + 2);
        f += &format!("\x1b[{};1H{bg}\x1b[2K {mark} {}{folder}{}{file}{gap}{}{right}{RESET}", 4 + n - top, c.muted, c.text, c.muted);
    }
    f += &format!("\x1b[{};3H{}{}{RESET}", height.saturating_sub(1), c.accent, clip_cells(&crate::audit::one_line(said), cols.saturating_sub(4)));
    f += &format!("\x1b[{height};2H{}{}{RESET}", c.dim, clip_cells(l.keys, cols.saturating_sub(2)));
    f
}

enum Chosen {
    Viewer(usize),
    Mirador(usize),
}

/// The list on screen until one is chosen, or None when you leave it. `q` and `sel` stay
/// for the next time.
fn choose(l: &List, q: &mut String, sel: &mut usize, said: &mut String) -> Result<Option<Chosen>, String> {
    let Some(scr) = Screen::enter(true) else { return Err(tr("not a terminal", "no hay una terminal").into()) };
    let c = Colors::load();
    let texts: Vec<String> = l.rows.iter().map(|(n, _)| norm(n)).collect();
    let mut before = String::new();
    loop {
        let words: Vec<String> = norm(q).split_whitespace().map(String::from).collect();
        let shown: Vec<usize> = (0..l.rows.len()).filter(|&i| words.iter().all(|w| texts[i].contains(w.as_str()))).collect();
        *sel = (*sel).min(shown.len().saturating_sub(1));
        if !scr.has_input() {
            let frame = draw(&c, scr.size(), l, &shown, q, *sel, said);
            if frame != before {
                out(&frame);
                before = frame;
            }
        }
        let Some(k) = scr.key(500) else { continue };
        said.clear();
        let last = shown.len().saturating_sub(1);
        match k.as_str() {
            "quit" => return Ok(None),
            "esc" if q.is_empty() => return Ok(None),
            "esc" | "\u{15}" => (*q, *sel) = (String::new(), 0),
            "enter" | "ctrl+o" => if let Some(&i) = shown.get(*sel) {
                return Ok(Some(if k == "enter" { Chosen::Viewer(i) } else { Chosen::Mirador(i) }));
            },
            "up" => *sel = sel.saturating_sub(1),
            "down" => *sel = (*sel + 1).min(last),
            "pgup" => *sel = sel.saturating_sub(10),
            "pgdn" => *sel = (*sel + 10).min(last),
            "home" => *sel = 0,
            "end" => *sel = last,
            "backspace" => {
                q.pop();
                *sel = 0;
            }
            m if m.starts_with("mouse:64:") => *sel = sel.saturating_sub(3),
            m if m.starts_with("mouse:65:") => *sel = (*sel + 3).min(last),
            ch if ch.chars().count() == 1 && !ch.starts_with(char::is_control) => {
                q.push_str(ch);
                *sel = 0;
            }
            _ => {}
        }
    }
}

/// What the viewers read for a file, its title and, of a workbook, the sheet: itself, or
/// that sheet as a table.
pub(crate) fn table_of(file: &Path, sheet: Option<&str>) -> Result<(PathBuf, String, Option<String>), String> {
    let title = visible(&file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), true).0;
    if !excel::is_book(file) {
        return Ok((file.to_path_buf(), title, None));
    }
    let (table, name, over) = excel::as_table(file, sheet)?;
    let out = match over {
        0 => String::new(),
        1 => tr(" (1 row above the header left out)", " (1 fila sobre el encabezado queda fuera)").into(),
        n => trf!(" ({n} rows above the header left out)", " ({n} filas sobre el encabezado quedan fuera)"),
    };
    Ok((table, format!("{title} · {}{out}", visible(&name, true).0), Some(name)))
}

/// The data files of the project `dir` is in, for Mirador's Files tab.
pub(crate) fn listed(dir: &Path) -> Value {
    let root = project(dir);
    let (files, whole) = find(&root, BUDGET);
    let since = |t: SystemTime| t.duration_since(SystemTime::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64());
    obj(vec![
        ("root", crate::profile::short(&root).into()),
        ("whole", whole.into()),
        ("files", Value::Arr(files.iter().map(|f| obj(vec![
            ("path", f.path.to_string_lossy().to_string().into()), ("name", f.name.clone().into()),
            ("size", size_text(f.size).into()), ("changed", since(f.changed).into())])).collect())),
    ])
}

/// Open a file, and a workbook's sheet, where it was asked for.
fn open(file: &Path, sheet: Option<&str>, mirador: bool) -> Result<(), String> {
    let (path, title, _) = table_of(file, sheet)?;
    if mirador {
        return crate::plots::table_to_mirador(&path.to_string_lossy(), &title, None);
    }
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    Command::new(me).arg("_table").arg(&path).env("CORRAL_TITLE", &title).env_remove("CORRAL_SESSION").status().map(|_| ()).map_err(|e| e.to_string())
}

/// `corral _files`: the window. CORRAL_DIR says the folder you were in.
pub fn popup() -> Result<(), String> {
    let dir = std::env::var_os("CORRAL_DIR").map(PathBuf::from).filter(|d| d.is_dir()).or_else(|| std::env::current_dir().ok()).unwrap_or_default();
    let root = project(&dir);
    let place = crate::profile::short(&root);
    if !std::io::stdout().is_terminal() {
        return Err(tr("not a terminal", "no hay una terminal").into());
    }
    out(&format!("\x1b[H\x1b[2J\x1b[1;3H{}", trf!("Looking for data in {place}…", "Buscando datos en {place}…")));
    let (mut q, mut sel, mut said) = (String::new(), 0, String::new());
    loop {
        // Looked for again each time: what a script just wrote is there.
        let (files, whole) = find(&root, BUDGET);
        let list = List {
            title: tr("Open a data file", "Abrir un archivo de datos").into(),
            under: if whole { place.clone() } else { trf!("{place}, not all of it: it is large", "{place}, no entera: es grande") },
            rows: files.iter().map(|f| (f.name.clone(), format!("{:>8}  {:>7}", size_text(f.size), ago(f.changed)))).collect(),
            empty: tr("No CSV, Parquet, JSON or Excel files here", "No hay archivos CSV, Parquet, JSON ni Excel aquí").into(),
            keys: tr("type to filter · ↑↓ select · Enter open · Ctrl+O in Mirador · Esc close", "escribe para filtrar · ↑↓ elegir · Enter abrir · Ctrl+O en Mirador · Esc cerrar"),
        };
        let (i, mirador) = match choose(&list, &mut q, &mut sel, &mut said)? {
            None => return Ok(()),
            Some(Chosen::Viewer(i)) => (i, false),
            Some(Chosen::Mirador(i)) => (i, true),
        };
        let file = &files[i];
        out(&format!("\x1b[H\x1b[2J\x1b[1;3H{}", trf!("Opening {}…", "Abriendo {}…", file.name)));
        let sheets = if excel::is_book(&file.path) { excel::sheets(&file.path) } else { Ok(Vec::new()) };
        let done = match sheets {
            Err(e) => Err(e),
            Ok(s) if s.len() < 2 => open(&file.path, None, mirador),
            Ok(s) => match sheet(&file.path, &file.name, &s, mirador) {
                Ok(true) => Ok(()),
                Ok(false) => continue, // back to the files
                Err(e) => Err(e),
            },
        };
        match done {
            Err(e) => said = e,
            // It is in the browser: nothing else to see here.
            Ok(()) if mirador => return Ok(()),
            Ok(()) => {}
        }
    }
}

/// A workbook's sheets, to choose one. Whether one went to Mirador (`mirador`): the
/// viewer comes back here, and Esc goes back to the files.
fn sheet(file: &Path, name: &str, sheets: &[String], mirador: bool) -> Result<bool, String> {
    let list = List {
        title: name.into(),
        under: tr("which sheet?", "¿qué hoja?").into(),
        rows: sheets.iter().map(|s| (visible(s, true).0, String::new())).collect(),
        empty: String::new(),
        keys: tr("type to filter · ↑↓ select · Enter open · Ctrl+O in Mirador · Esc back", "escribe para filtrar · ↑↓ elegir · Enter abrir · Ctrl+O en Mirador · Esc volver"),
    };
    let (mut q, mut sel, mut said) = (String::new(), 0, String::new());
    loop {
        let (i, mirador) = match choose(&list, &mut q, &mut sel, &mut said)? {
            None => return Ok(false),
            Some(Chosen::Viewer(i)) => (i, mirador),
            Some(Chosen::Mirador(i)) => (i, true),
        };
        match open(file, Some(&sheets[i]), mirador) {
            Err(e) => said = e,
            Ok(()) if mirador => return Ok(true),
            Ok(()) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_data_file_goes_by_its_name() {
        for n in ["a.csv", "A.CSV", "b.csv.gz", "c.parquet", "d.xlsx", "e.v2.json", "f.tsv"] {
            assert!(is_data(n), "{n}");
        }
        for n in ["~$d.xlsx", ".hidden.csv", "csv", ".csv", "package.json", "notes.txt", "old.xls", "acsv"] {
            assert!(!is_data(n), "{n}");
        }
    }

    /// Newest first, through links and once each, without tools' folders; and the project
    /// is the folder with its mark, wherever in it you are.
    #[test]
    fn the_projects_data_files_are_found() {
        let root = crate::testdir::Gone::empty(std::env::temp_dir().join(format!("corral-data-files-{}", std::process::id())));
        let root = &root.0;
        for d in ["p/.git", "p/data/2024", "p/renv", "p/scripts", "p/build", "shared"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        for (i, f) in ["p/data/2024/old.csv", "p/data/b.xlsx", "shared/new.parquet", "p/renv/no.csv", "p/build/no.json", "p/build/CACHEDIR.TAG", "p/scripts/a.R"].iter().enumerate() {
            std::fs::write(root.join(f), "x").unwrap();
            std::fs::File::options().append(true).open(root.join(f)).unwrap().set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1000 + i as u64)).unwrap();
        }
        std::os::unix::fs::symlink(root.join("shared"), root.join("p/linked")).unwrap();
        std::os::unix::fs::symlink(root.join("p"), root.join("p/data/again")).unwrap();
        let at = project(&root.join("p/data/2024"));
        assert_eq!(at, root.join("p"));
        let (files, whole) = find(&at, Duration::from_secs(20));
        assert_eq!(files.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["linked/new.parquet", "data/b.xlsx", "data/2024/old.csv"]);
        assert!(whole);
        assert!(!find(&at, Duration::ZERO).1);
    }

    /// Every line fits, the end of a long path shows, and the one selected stays in view.
    #[test]
    fn the_window_fits() {
        let list = List {
            title: "Open".into(), under: "~/p".into(), empty: "None".into(), keys: "Enter open",
            rows: (0..30).map(|i| (format!("data/{}/file{i}.csv", "largo/".repeat(20)), "1.2 MB   3 h".to_string())).collect(),
        };
        let shown: Vec<usize> = (0..30).collect();
        let frame = draw(&Colors::load(), (50, 12), &list, &shown, "", 29, "");
        let lines: Vec<String> = frame.split("\x1b[").skip(1).fold(vec![String::new()], |mut lines, piece| {
            let end = piece.find(|c: char| c.is_ascii_alphabetic()).unwrap();
            if piece.as_bytes()[end] == b'H' {
                lines.push(String::new());
            }
            lines.last_mut().unwrap().push_str(&piece[end + 1..]);
            lines
        });
        assert!(lines.iter().all(|l| cells(l) <= 50), "{lines:#?}");
        assert!(lines.iter().any(|l| l.contains("▸ …") && l.contains("/file29.csv")), "{lines:#?}");
        assert!(draw(&Colors::load(), (50, 12), &list, &[], "zzz", 0, "").contains("None has") || crate::i18n::es());
    }
}
