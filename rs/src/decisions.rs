//! `corral decide`: the choices you made about a project's analysis (who is in, a
//! threshold, a denominator), kept in the project's DECISIONS.md, one line each, newest
//! last. It is a text file of the project's: git versions it, your team reads it, and you
//! edit it as any other.
//!
//! The reviewers (crate::turn, crate::review) get it with every brief. Before it, what you
//! decided reached them only as a check's label in the audit log, and only for a day after
//! a concern about it: on a real project, a choice made on a Sunday was doubted again on
//! the Tuesday, and its user had to make it twice.
//!
//! An agent can only propose one: a popup shows you the line, and nothing is written
//! without your yes. An agent that edits the file with its own tools isn't stopped, as with
//! any file of the project: git shows it.

use crate::env;
use crate::i18n::tr;
use crate::json::{obj, Value};
use std::io::Write;
use std::path::{Path, PathBuf};

/// The file, in the project's folder.
pub(crate) const FILE: &str = "DECISIONS.md";
/// The longest decision: a line or two, with its reason.
const MAX_CHARS: usize = 600;
/// What a brief holds of the file: its end, where the latest are, about 100 of them.
const MAX_BRIEF_BYTES: usize = 30_000;

fn usage() -> &'static str {
    tr("usage: corral decide \"WHAT YOU DECIDED, AND WHY\" [--root FOLDER]   (keeps it in the project's DECISIONS.md, which every review reads)\n\
        \x20      corral decide [--root FOLDER]   (the project's decisions)",
       "uso: corral decide \"LO QUE DECIDISTE, Y POR QUÉ\" [--root CARPETA]   (lo guarda en el DECISIONS.md del proyecto, que lee cada revisión)\n\
        \x20    corral decide [--root CARPETA]   (las decisiones del proyecto)")
}

pub fn run(args: &[String]) -> Result<(), String> {
    if env::wants_help(args) {
        println!("{}", usage());
        return Ok(());
    }
    let (mut given, mut root) = (Vec::new(), None::<PathBuf>);
    let mut rest = args.iter();
    while let Some(a) = rest.next() {
        match a.as_str() {
            "--root" => root = Some(PathBuf::from(rest.next().ok_or(usage())?)),
            o if o.starts_with("--") => return Err(trf!("unknown option {o}\n{}", "opción desconocida {o}\n{}", usage())),
            t => given.push(t.to_string()),
        }
    }
    if given.len() > 1 {
        return Err(usage().into());
    }
    let root = project(root.as_deref())?;
    let Some(text) = given.first() else {
        return list(&root);
    };
    let text = line_of(text)?;
    let file = file_of(&root)?;
    let shown = crate::profile::short(&file);
    let agent = crate::theme::agent_caller();
    let mark = if agent { "[corral] " } else { "" };
    if last_is(&std::fs::read_to_string(&file).unwrap_or_default(), &text) {
        println!("{mark}{}", trf!("{shown} already has it.", "{shown} ya la tiene."));
        return Ok(());
    }
    if agent {
        // By its folder's name: the whole path would take the popup's row.
        let name = file.parent().and_then(Path::file_name).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let note = match crate::eval::approve_decision(&name, &text) {
            Ok(crate::eval::Approval::Refused(note)) => note,
            Ok(_) => {
                keep_and_log(&file, &root, &text, "agent")?;
                println!("{mark}{}", trf!("the user confirmed it: it is in {shown}, and every review of this project reads it.",
                                          "el usuario la confirmó: quedó en {shown}, y cada revisión de este proyecto la lee."));
                return Ok(());
            }
            Err(e) => {
                audit_line("not asked", &root, &text, "agent", None);
                println!("{mark}{e}");
                std::process::exit(3);
            }
        };
        audit_line("refused", &root, &text, "agent", note.as_deref());
        println!("{mark}{}", tr("the user didn't confirm it as their decision: it wasn't kept.", "el usuario no la confirmó como decisión suya: no se guardó."));
        if let Some(n) = note {
            println!("{mark}\"{n}\"");
        }
        std::process::exit(3);
    }
    keep_and_log(&file, &root, &text, "you")?;
    println!("{}", trf!("Kept in {shown}: every review of this project reads it.", "Guardada en {shown}: cada revisión de este proyecto la lee."));
    Ok(())
}

/// The project a decision is about: the folder given, else the one this workspace's
/// console started in, whose turns are reviewed as its project's (crate::turn), else the
/// one this folder is in. Never your home folder: its file would be no project's.
fn project(given: Option<&Path>) -> Result<PathBuf, String> {
    let real = |d: &Path| std::fs::canonicalize(d).map_err(|e| format!("{}: {e}", d.display()));
    let root = match given {
        Some(g) => real(g)?,
        None => {
            let console = crate::profile::console_here()
                .and_then(|s| s.get("started_in").str().or(s.get("cwd").str()).map(PathBuf::from))
                .and_then(|d| real(&d).ok());
            match console {
                Some(d) => d,
                None => crate::verify::folder_root(&real(&std::env::current_dir().map_err(|e| e.to_string())?)?),
            }
        }
    };
    if !root.is_dir() {
        return Err(trf!("{} isn't a folder", "{} no es una carpeta", root.display()));
    }
    if root.parent().is_none() || real(&env::home()).is_ok_and(|h| h == root) {
        return Err(trf!("{} isn't a project's folder: name it with --root", "{} no es la carpeta de un proyecto: indícala con --root", root.display()));
    }
    Ok(root)
}

/// The file that keeps `root`'s decisions: the closest one from there up to the folder that
/// marks the project (a console can start in a folder inside it), else a new one in that
/// folder, where the reviews of any part of the project find it. Never through a link: a
/// repository you cloned could point it at a file of yours, which would go to the reviewer.
fn file_of(root: &Path) -> Result<PathBuf, String> {
    let top = crate::verify::marked_folder(root).unwrap_or_else(|| root.to_path_buf());
    let file = root.ancestors().take_while(|d| d.starts_with(&top)).map(|d| d.join(FILE)).find(|f| f.is_file() || f.is_symlink())
        .unwrap_or_else(|| top.join(FILE));
    if file.is_symlink() {
        return Err(trf!("{} is a link, and Corral doesn't follow it: keep the decisions in a file of the project's own",
                        "{} es un enlace, y Corral no lo sigue: guarda las decisiones en un archivo propio del proyecto", file.display()));
    }
    Ok(file)
}

/// A decision as its line keeps it: one line, with nothing hidden in it.
fn line_of(text: &str) -> Result<String, String> {
    let words = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let line = crate::audit::one_line(&words);
    let chars = line.chars().count();
    match chars {
        0 => Err(usage().into()),
        n if n > MAX_CHARS => Err(trf!("a decision takes at most {MAX_CHARS} characters, and this one has {n}: say what was chosen and why",
                                       "una decisión tiene como máximo {MAX_CHARS} caracteres, y esta tiene {n}: di qué se eligió y por qué")),
        _ => Ok(line),
    }
}

/// Whether the file's latest decision is this one, on any date. An earlier one said again
/// goes in again: a later one may have gone against it, and the last holds.
fn last_is(file: &str, text: &str) -> bool {
    file.lines().rev().find_map(|l| l.trim().strip_prefix("- "))
        .is_some_and(|l| l == text || l.split_once(": ").is_some_and(|(_, t)| t == text))
}

/// Keeps a decision, and says in the audit log that it was kept, or that it couldn't be:
/// the yes was given either way.
fn keep_and_log(file: &Path, root: &Path, text: &str, asked_by: &str) -> Result<(), String> {
    let done = keep(file, text);
    match &done {
        Ok(()) => audit_line("kept", root, text, asked_by, None),
        Err(e) => audit_line("not kept", root, text, asked_by, Some(e)),
    }
    done
}

/// Adds a decision at the end of the file, with today's date. In one write, so that two at
/// once don't mix.
fn keep(file: &Path, text: &str) -> Result<(), String> {
    let (y, mo, d, ..) = env::local_now();
    let before = match std::fs::read_to_string(file) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("{}: {e}", file.display())),
    };
    let mut add = String::new();
    if before.is_empty() {
        add += tr("# Decisions\n\n\
                   What was decided about this project's analysis, confirmed by its user, newest last: when two disagree, the later one holds. \
                   Corral's reviews read this file. Edit it as you like; `corral decide` adds a line.\n\n",
                  "# Decisiones\n\n\
                   Lo que se decidió sobre el análisis de este proyecto, confirmado por su usuario, lo más nuevo al final: si dos se contradicen, vale la última. \
                   Las revisiones de Corral leen este archivo. Edítalo como quieras; `corral decide` agrega una línea.\n\n");
    } else if !before.ends_with('\n') {
        add += "\n";
    }
    add += &format!("- {y:04}-{mo:02}-{d:02}: {text}\n");
    std::fs::OpenOptions::new().create(true).append(true).open(file)
        .and_then(|mut f| f.write_all(add.as_bytes()))
        .map_err(|e| format!("{}: {e}", file.display()))
}

fn list(root: &Path) -> Result<(), String> {
    let file = file_of(root)?;
    match std::fs::read_to_string(&file) {
        // Another's text, a teammate's say: nothing in it acts on the terminal.
        Ok(t) => {
            println!("{}\n", crate::profile::short(&file));
            for l in t.lines() {
                println!("{}", crate::term::visible(l, false).0);
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => println!("{}", trf!(
            "No decisions kept in {} yet: corral decide \"what you decided, and why\" keeps the first.",
            "Todavía no hay decisiones guardadas en {}: corral decide \"lo que decidiste, y por qué\" guarda la primera.", crate::profile::short(file.parent().unwrap_or(root)))),
        Err(e) => return Err(format!("{}: {e}", file.display())),
    }
    Ok(())
}

/// The decisions in the audit log: one kept, refused, that couldn't be asked about, or that
/// couldn't be written.
fn audit_line(decision: &str, root: &Path, text: &str, asked_by: &str, note: Option<&str>) {
    let mut e = obj(vec![
        ("decision", decision.into()),
        ("lang", "decide".into()),
        ("agent_pane", std::env::var("HERDR_PANE_ID").ok().map(Value::from).unwrap_or(Value::Null)),
        ("workspace", env::current_workspace().map(Value::from).unwrap_or(Value::Null)),
        ("project", crate::audit::project_of(root).into()),
        ("code", text.into()),
        ("asked_by", asked_by.into()),
    ]);
    if let Some(n) = note {
        e.set("note", n.into());
    }
    crate::audit::record(e);
}

/// The project's decisions as a reviewer's brief holds them: the file's text, its latest
/// lines when it is long. None without a file, with an empty one, or with a link.
pub(crate) fn for_brief(root: &Path) -> Option<String> {
    let root = std::fs::canonicalize(root).ok()?;
    let text = std::fs::read(file_of(&root).ok()?).ok().map(|b| String::from_utf8_lossy(&b).into_owned())?;
    // Its title would read as one of the brief's, and a fence would end the one it goes in.
    let lines: Vec<&str> = text.lines().map(str::trim_end).filter(|l| !l.is_empty() && !l.starts_with('#') && !l.trim_start().starts_with("```")).collect();
    let (mut left, mut from) = (MAX_BRIEF_BYTES, lines.len());
    while from > 0 && lines[from - 1].len() < left {
        from -= 1;
        left -= lines[from].len() + 1;
    }
    let mut out = String::new();
    if from > 0 {
        out += &format!("({from} earlier line(s) aren't shown)\n");
    }
    out += &lines[from..].join("\n");
    (!lines.is_empty()).then_some(out)
}

/// The section of a brief with the project's decisions; `unless`: what lets the code go
/// against one ("the request above asks for something else").
pub(crate) fn section(decided: &str, unless: &str) -> String {
    format!("\n# What the user decided in this project\n\nThe project's {FILE} keeps the choices its user made about the analysis, oldest first; when two \
disagree, the later one holds. A choice one of them states isn't an assumption, and isn't doubtful for being a choice: what is left to judge is \
whether the code does it. Code that goes against one that still holds is wrong, and why names the decision, unless {unless}. One about something \
this code doesn't do doesn't count.\n\n```md\n{decided}\n```\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project_dir(name: &str) -> crate::testdir::Gone {
        crate::testdir::Gone::empty(std::env::temp_dir().join(format!("corral-decide-{name}-{}", std::process::id())))
    }

    /// The first decision makes the file; the next go at its end, each on a line with its date,
    /// after text that didn't end its line too, and what the user wrote stays.
    #[test]
    fn decisions_go_at_the_end_of_the_file() {
        let dir = project_dir("keep");
        let file = dir.0.join(FILE);
        keep(&file, "adults are 18 and over").unwrap();
        let first = std::fs::read_to_string(&file).unwrap();
        assert!(first.starts_with("# Deci") && first.ends_with(": adults are 18 and over\n"), "{first}");
        std::fs::write(&file, format!("{first}- by hand, no date")).unwrap();
        keep(&file, "the trend uses the 10 fixed services").unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        let last: Vec<&str> = text.lines().rev().take(3).collect();
        let (y, mo, d, ..) = env::local_now();
        assert_eq!(last[0], format!("- {y:04}-{mo:02}-{d:02}: the trend uses the 10 fixed services"));
        assert_eq!(last[1], "- by hand, no date");
        assert!(last[2].ends_with(": adults are 18 and over"));
        assert_eq!(text.matches("# Deci").count(), 1, "{text}");
        // The same as the latest is there already; an earlier one said again isn't: the last holds.
        assert!(last_is(&text, "the trend uses the 10 fixed services") && !last_is(&text, "the trend"), "{text}");
        assert!(!last_is(&text, "adults are 18 and over") && last_is("- by hand, no date\n\n", "by hand, no date") && !last_is("", "x"));
    }

    /// One line, whatever it came as; empty and too long are said, not cut.
    #[test]
    fn a_decision_is_one_line() {
        assert_eq!(line_of("  adults:\n 18 and\tover ").unwrap(), "adults: 18 and over");
        assert!(!line_of("a\u{1b}[2Jb").unwrap().contains('\u{1b}'));
        assert!(line_of(" \n ").is_err());
        assert!(line_of(&"x".repeat(MAX_CHARS)).is_ok() && line_of(&"x".repeat(MAX_CHARS + 1)).is_err());
    }

    /// From a folder inside the project, its file is the project's; past the folder that
    /// marks the project, another one's isn't.
    #[test]
    fn the_file_is_the_project_s() {
        let dir = project_dir("file");
        let top = std::fs::canonicalize(&dir.0).unwrap();
        let (project, inside) = (top.join("study"), top.join("study/analysis"));
        std::fs::create_dir_all(&inside).unwrap();
        std::fs::write(project.join("study.Rproj"), "").unwrap();
        std::fs::write(top.join(FILE), "- someone else's\n").unwrap();
        assert_eq!(file_of(&inside).unwrap(), project.join(FILE), "none yet: one in the project's folder");
        assert_eq!(for_brief(&inside), None);
        std::fs::write(project.join(FILE), "# Decisions\n\n- 2026-12-13: the coverage runs on the whole series\n").unwrap();
        assert_eq!(file_of(&inside).unwrap(), project.join(FILE));
        assert_eq!(for_brief(&inside).as_deref(), Some("- 2026-12-13: the coverage runs on the whole series"));
    }

    /// A link isn't followed, to read or to write: a cloned repository's could point at a file
    /// of yours. One that points nowhere yet neither: writing through it would make the file.
    #[test]
    fn a_link_isnt_followed() {
        let dir = project_dir("link");
        let top = std::fs::canonicalize(&dir.0).unwrap();
        let project = top.join("study");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(project.join("study.Rproj"), "").unwrap();
        for target in ["secrets", "not-there"] {
            std::fs::write(top.join("secrets"), "TOKEN=abc\n").unwrap();
            std::os::unix::fs::symlink(top.join(target), project.join(FILE)).unwrap();
            assert!(file_of(&project).is_err_and(|e| e.contains(FILE)), "{target}");
            assert_eq!(for_brief(&project), None, "{target}");
            std::fs::remove_file(project.join(FILE)).unwrap();
        }
    }

    /// A brief gets them whatever their age, without the titles and fences that would break
    /// it, and of a long file, its latest whole lines.
    #[test]
    fn the_brief_holds_the_latest() {
        let dir = project_dir("brief");
        std::fs::write(dir.0.join("study.Rproj"), "").unwrap();
        std::fs::write(dir.0.join(FILE), "# What to do\n```\n\n- 2019-01-01: old, and it holds\n").unwrap();
        assert_eq!(for_brief(&dir.0).as_deref(), Some("- 2019-01-01: old, and it holds"));
        let many: String = (0..1000).map(|i| format!("- 2026-12-25: decision {i} {}\n", "x".repeat(80))).collect();
        std::fs::write(dir.0.join(FILE), many).unwrap();
        let b = for_brief(&dir.0).unwrap();
        assert!(b.len() < MAX_BRIEF_BYTES + 100 && b.contains("decision 999 ") && !b.contains("decision 0 "), "{}", b.len());
        assert!(b.starts_with('(') && b.lines().skip(1).all(|l| l.starts_with("- 2026-12-25: decision ")), "{}", &b[..200]);
        std::fs::write(dir.0.join(FILE), "\n").unwrap();
        assert_eq!(for_brief(&dir.0), None);
    }
}
