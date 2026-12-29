//! Whether a script that deletes files runs as it did before. Deleting asks every time, and an
//! agent runs the same script again and again: on a real day, 9 of 21 questions repeated an
//! unlink() already approved in the same script, 3 of them in the same run. A yes can hold for
//! the session while the next run is the same, and this says when: a mark of all it is told.
//!
//! That is the script and those it loads, as written; its arguments, its folder and the
//! variables its code could read; and the project's settings. A change in any of them asks
//! again, also in a line that has nothing to do with the delete: Corral doesn't tell which lines
//! decide what is deleted. Three versions of this followed the names from the delete back to the
//! folder, and in the pairs of scripts of three reviews each missed ways in which other code
//! changes it. What the folder, a table or a database holds isn't in the mark: the same script
//! deletes what it finds there then.
//!
//! None, and the delete asks every time, when Corral can't see all of it: a script whose name
//! isn't in the code, code loaded in another way, or settings it names and aren't found.

use crate::risk::{names_at, read_code};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// The largest script or file with settings that is read.
const FILE_MOST: u64 = 1 << 20;

/// Files with settings, by how they end. Some are read without the code naming them (.env,
/// config.yml), so those in the folder, and in its folders for them, always count.
const SETTINGS: &[&str] = &["yml", "yaml", "toml", "ini", "cfg", "conf", "env", "renviron", "properties", "dcf"];
const SETTINGS_IN: &[&str] = &["", "config", "conf"];
/// Files that can hold settings or a list of files, but mostly are data or results.
const LISTS: &[&str] = &["json", "txt", "csv", "tsv"];

/// Ways to run a project's code that isn't followed, by the last part of their name: which
/// files it is in, or what a document's chunks load. source() and import are followed.
const R_LOADERS: &[&str] = &["parse", "dget", "load_all", "tar_source", "source_python", "py_run_file", "source_file", "render", "knit", "quarto_render"];
const PY_LOADERS: &[&str] = &["exec", "execfile", "import_module", "__import__", "run_module", "spec_from_file_location", "reload"];

/// A script the run reads: its name, as the reasons give it ("R/clean.R"), and its text.
pub(crate) type Script = (String, String);

/// The mark of a run: of `scripts`, the ones it loads included, and all it is `told` besides.
pub(crate) fn mark(scripts: &[Script], told: &[String]) -> String {
    let mut all = String::new();
    for part in scripts.iter().flat_map(|(name, text)| [name, text]).chain(told) {
        // Each with its length, so that two runs can't read the same.
        all += &format!("{}:{part}\n", part.len());
    }
    crate::sha256::sha256_hex(all.as_bytes())
}

/// The variables of the environment the scripts could read, each with its value: those whose
/// name is anywhere in their text, however they read it (a helper given "OUT", "$OUT/a"), or
/// that start or end as one built there does (`paste0("OUT_", year)`, `paste("OUT", year,
/// sep = "_")`).
pub(crate) fn variables_told(scripts: &[Script], set: &[(String, String)]) -> Vec<String> {
    let words: HashSet<&str> = scripts.iter().flat_map(|(_, t)| t.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))).filter(|w| !matches!(*w, "" | "_")).collect();
    let pieces: Vec<&str> = words.iter().copied().filter(|w| w.starts_with('_') || w.ends_with('_')).collect();
    let mut out: Vec<String> = set.iter()
        .filter(|(name, _)| words.contains(name.as_str()) || name.match_indices('_').any(|(i, _)| words.contains(&name[..i])) || pieces.iter().any(|p| (p.ends_with('_') && name.starts_with(p)) || (p.starts_with('_') && name.ends_with(p))))
        .map(|(name, value)| format!("{name}={value}")).collect();
    out.sort();
    out
}

/// Whether a file's name ends as one of these, `.env` and `.env.production` too.
fn ends(name: &str, these: &[&str]) -> bool {
    let name = name.rsplit('/').next().unwrap_or(name).trim().to_ascii_lowercase();
    name.rsplit_once('.').is_some_and(|(_, end)| these.contains(&end)) || (these.contains(&"env") && name.starts_with(".env."))
}

/// What the scripts are told by files that aren't code, each with a sha256 of what it says:
/// the folder's settings, and the settings and lists that a string of theirs or an argument
/// (`--config=setup/paths.yml`) names, from `folder` or next to the script, alone or after the
/// string before it (`file.path("config", "paths.yml")`). None when they name settings that
/// aren't found.
pub(crate) fn files_told(python: bool, scripts: &[Script], args: &[String], main: &Path, folder: &Path) -> Option<Vec<String>> {
    let places = [folder, main.parent().unwrap_or(folder)];
    let mut files: Vec<PathBuf> = Vec::new();
    for place in places.iter().flat_map(|p| SETTINGS_IN.iter().map(|d| p.join(d))) {
        files.extend(std::fs::read_dir(place).into_iter().flatten().flatten().filter(|e| ends(&e.file_name().to_string_lossy(), SETTINGS)).map(|e| e.path()));
    }
    let given = args.iter().map(|a| a.rsplit('=').next().unwrap_or(a).to_string()).collect();
    for strings in scripts.iter().map(|(_, text)| read_code(text, python).strings).chain([given]) {
        let mut before = String::new();
        for s in strings {
            // Not a pattern (`list.files(pattern = "*.yml")`) nor an address.
            let named = s.len() < 500 && !s.contains("://") && !s.contains('*');
            let settings = named && ends(&s, SETTINGS);
            if settings || (named && ends(&s, LISTS)) {
                // All it could be: "paths.yml" and "config/paths.yml".
                let known = files.len();
                for p in [&s, &format!("{before}/{s}")] {
                    files.extend(places.iter().filter_map(|d| crate::risk::resolve_path(Some(d), p)).filter(|f| f.is_file()));
                }
                if settings && files.len() == known {
                    return None;
                }
            }
            before = s;
        }
    }
    Some(each_says(files))
}

/// What R reads as it starts: the variables of `environ`, and the code of `profile` and of the
/// scripts it loads, renv's among them. None when it doesn't say which.
pub(crate) fn start_told(environ: Vec<PathBuf>, profile: Option<PathBuf>, folder: &Path) -> Option<Vec<String>> {
    let mut files = environ;
    if let Some(p) = profile {
        for script in crate::risk::every_script_loaded(&std::fs::read_to_string(&p).ok()?, false)? {
            files.push(crate::risk::resolve_path(Some(folder), &script)?);
        }
        files.push(p);
    }
    Some(each_says(files))
}

/// Those that are there, each once, with what it says.
fn each_says(mut files: Vec<PathBuf>) -> Vec<String> {
    files.retain(|f| f.is_file());
    files.sort();
    files.dedup();
    files.iter().map(|f| format!("{} {}", f.display(), says(f))).collect()
}

/// What a file says, by its sha256; of a large one, its size and when it changed.
fn says(file: &Path) -> String {
    let Ok(about) = std::fs::metadata(file) else { return "unread".into() };
    if about.len() > FILE_MOST {
        return format!("{} {:?}", about.len(), about.modified().ok());
    }
    std::fs::read(file).map_or("unread".into(), |text| crate::sha256::sha256_hex(&text))
}

/// `scripts` with those they load, each once, and those these load; and the project's own
/// modules they import, since a path set in config.py is in its text, not in the script's.
/// None when one can't be read, isn't named in the code, or could be somewhere else than next
/// to the script, in `folder` or in its src/ (sys.path, a relative import).
pub(crate) fn with_loaded(python: bool, mut scripts: Vec<Script>, main: &Path, folder: &Path) -> Option<Vec<Script>> {
    if python && std::env::var_os("PYTHONPATH").is_some_and(|p| !p.is_empty()) {
        return None;
    }
    let text_of = |file: &Path| {
        let small = std::fs::metadata(file).is_ok_and(|m| m.len() <= FILE_MOST);
        small.then(|| std::fs::read_to_string(file).ok()).flatten()
    };
    let src = folder.join("src");
    let dirs = [main.parent().unwrap_or(folder), folder, &src];
    let mut at = 0;
    while at < scripts.len() {
        let text = scripts[at].1.clone();
        at += 1;
        if loads_unseen(&text, python) {
            return None;
        }
        for p in crate::risk::every_script_loaded(&text, python)? {
            let file = crate::risk::resolve_path(Some(folder), &p)?;
            if !scripts.iter().any(|(n, _)| *n == p) {
                scripts.push((p, text_of(&file)?));
            }
        }
        if !python {
            continue;
        }
        for module in crate::risk::code_files_named(&text, "python").1 {
            // `import a.b` runs a/__init__.py too, when there is one, and `from a.b import c`
            // names a.b.c.
            let parts = module.match_indices('.').map(|(i, _)| i).chain([module.len()]).map(|end| module[..end].replace('.', "/"));
            for p in parts {
                let first = dirs.iter().flat_map(|d| [format!("{p}.py"), format!("{p}/__init__.py")].map(|f| d.join(f))).find(|f| f.is_file());
                let Some(file) = first else { continue };
                let name = file.display().to_string();
                if !scripts.iter().any(|(n, _)| *n == name) {
                    scripts.push((name, text_of(&file)?));
                }
            }
        }
    }
    Some(scripts)
}

/// Whether a script loads code in a way that doesn't say which: one of those above, source()
/// given to another function (`walk(files, source)`), a folder for Python to look in.
fn loads_unseen(text: &str, python: bool) -> bool {
    let read = read_code(text, python);
    if python && (text.contains("sys.path") || text.lines().any(|l| l.trim_start().starts_with("from ."))) {
        return true;
    }
    let names = names_at(&read.text);
    if python {
        return names.iter().any(|(name, ..)| PY_LOADERS.contains(&name.rsplit('.').next().unwrap_or(name)) || (name.ends_with("run_path") && name != "runpy.run_path"));
    }
    let text: Vec<char> = read.text.chars().collect();
    names.iter().any(|(whole, call, start)| {
        let (package, name) = whole.rsplit_once("::").unwrap_or(("", whole));
        let given = !call && matches!(name, "source" | "sys.source")
            && text[start + whole.chars().count()..].iter().find(|c| !c.is_whitespace()).is_some_and(|c| matches!(c, ')' | ','));
        given || R_LOADERS.contains(&name) || matches!(package.trim_end_matches(':'), "box" | "import")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> crate::testdir::Gone {
        crate::testdir::Gone::empty(std::env::temp_dir().join(format!("corral-deletes-{name}-{}", std::process::id())))
    }

    fn one(code: &str) -> Vec<Script> {
        vec![("a".to_string(), code.to_string())]
    }

    /// Any change is another run: in the code, in what it is told, or in which part says it.
    #[test]
    fn the_same_run_has_the_same_mark() {
        let told = |t: &[&str]| t.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let first = mark(&one("unlink(a)"), &told(&["x", "y"]));
        assert_eq!(first, mark(&one("unlink(a)"), &told(&["x", "y"])));
        for other in [mark(&one("unlink(b)"), &told(&["x", "y"])), mark(&one("unlink(a)"), &told(&["x"])), mark(&one("unlink(a)"), &told(&["xy"])),
                      mark(&one("unlink(a)"), &told(&["x\n1:y"])), mark(&[], &told(&["a", "unlink(a)", "x"]))] {
            assert_ne!(first, other);
        }
    }

    /// A variable counts however the code reads it, and one the code doesn't name doesn't.
    #[test]
    fn the_variables_a_script_could_read_count() {
        let set = [("OUT", "a"), ("OUT_2026", "b"), ("LANG", "c"), ("_", "d"), ("D", "e")].map(|(n, v)| (n.to_string(), v.to_string()));
        let told = |code: &str| variables_told(&one(code), &set);
        for code in ["unlink(Sys.getenv('OUT'))", "os.remove(os.environ[\"OUT\"])", "from os import getenv\ngetenv('OUT')", "os.path.expandvars('$OUT/tmp')", "setting(\"OUT\")", "Sys.getenv(c(out = 'OUT'))"] {
            // OUT_2026 too: `paste("OUT", year, sep = "_")` could be how it is named.
            assert_eq!(told(code), ["OUT=a", "OUT_2026=b"], "{code}");
        }
        assert_eq!(told("unlink(Sys.getenv(paste0('OUT_', year)))"), ["OUT_2026=b"]);
        assert_eq!(told("os.remove(os.environ[f'{what}_2026'])"), ["OUT_2026=b"]);
        assert_eq!(told("unlink(Sys.getenv('D'), recursive = TRUE)"), ["D=e"]);
        assert!(told("for _ in x:\n    os.remove('LAYOUT')").is_empty());
    }

    /// A file with settings counts with what it says, and when the code names one that isn't
    /// found, nothing is sure. A list counts when it is found: it can be a result.
    #[test]
    fn files_with_settings_count() {
        let dir = folder("settings");
        std::fs::create_dir_all(dir.join("config")).unwrap();
        std::fs::create_dir_all(dir.join("run")).unwrap();
        std::fs::create_dir_all(dir.join("setup")).unwrap();
        let files = ["paths.yml", "config/paths.yml", "setup/paths.yml", "setup/run.toml", "old.txt", "old.csv", ".env", ".env.firm", "run/beside.json"];
        for f in files {
            std::fs::write(dir.join(f), "out: a").unwrap();
        }
        let told = |python: bool, code: &str| files_told(python, &one(code), &[], &dir.join("run/a"), &dir);
        for (python, code, file) in [(false, "cfg <- yaml::read_yaml('paths.yml')", "paths.yml"), (false, "read_yaml(here::here('config', 'paths.yml'))", "config/paths.yml"),
                                     (true, "yaml.safe_load(open('setup/paths.yml'))", "setup/paths.yml"), (true, "open(Path('setup') / 'run.toml')", "setup/run.toml"),
                                     (false, "config::get('out')", "config/paths.yml"), (false, "glue('{read_yaml(\\\"paths.yml\\\")$out}')", "paths.yml"),
                                     (false, "load_dot_env('.env.firm')", ".env.firm"),
                                     (false, "unlink(readLines('old.txt'))", "old.txt"), (false, "unlink(read.csv('old.csv')$path)", "old.csv"),
                                     (true, "json.load(open(HERE / 'beside.json'))", "run/beside.json"), (false, "unlink(Sys.getenv('OUT'))", ".env")] {
            let first = told(python, code);
            assert!(first.is_some() && first == told(python, code), "{code}");
            std::fs::write(dir.join(file), "out: b").unwrap();
            assert_ne!(first, told(python, code), "{code}");
            std::fs::write(dir.join(file), "out: a").unwrap();
        }
        // Named by an argument.
        for arg in ["setup/paths.yml", "--config=setup/paths.yml"] {
            let with = || files_told(false, &one("cfg <- yaml::read_yaml(commandArgs(TRUE)[1])"), &[arg.to_string()], &dir.join("a"), &dir);
            let first = with();
            std::fs::write(dir.join("setup/paths.yml"), "out: b").unwrap();
            assert!(first.is_some() && first != with(), "{arg}");
            std::fs::write(dir.join("setup/paths.yml"), "out: a").unwrap();
        }
        let plain = told(false, "x <- 1");
        assert!(plain.is_some());
        for (python, code) in [(false, "read_yaml(file.path(dir, 'other.yml'))"), (true, "open(f'config_{env}.yml')"), (false, "read_yaml(paste0('config_', env, '.yml'))"), (false, "dotenv::load_dot_env('firm.env')")] {
            assert_eq!(told(python, code), None, "{code}");
        }
        for code in ["write.csv(d, 'new.csv')", "write_json(about, paste0(model, '_about.json'))", "list.files('out', pattern = '*.yml')", "download('https://example.org/a.json')"] {
            assert_eq!(told(false, code), plain, "{code}");
        }
    }

    /// What R reads as it starts counts with the scripts it loads.
    #[test]
    fn what_r_reads_as_it_starts_counts() {
        let dir = folder("start");
        std::fs::create_dir_all(dir.join("renv")).unwrap();
        for (f, text) in [(".Renviron", "OUT=a"), (".Rprofile", "source('renv/activate.R')\nsource('paths.R')"), ("renv/activate.R", "eval(parse(text = 'x'))"), ("paths.R", "OUT <- 'a'")] {
            std::fs::write(dir.join(f), text).unwrap();
        }
        let told = || start_told(vec![dir.join(".Renviron"), dir.join("gone")], Some(dir.join(".Rprofile")), &dir);
        let first = told();
        assert!(first.as_ref().is_some_and(|f| f.len() == 4), "{first:?}");
        for f in [".Renviron", "paths.R", "renv/activate.R"] {
            let was = std::fs::read(dir.join(f)).unwrap();
            std::fs::write(dir.join(f), "OUT <- 'b'").unwrap();
            assert_ne!(first, told(), "{f}");
            std::fs::write(dir.join(f), was).unwrap();
        }
        assert_eq!(first, told());
        std::fs::write(dir.join(".Rprofile"), "source(file.path(d, 'x.R'))").unwrap();
        assert_eq!(told(), None);
        assert_eq!(start_told(Vec::new(), None, &dir), Some(Vec::new()));
    }

    /// The scripts and the project's own modules a script loads are read with it, and those
    /// they load; one that isn't named, or can't be read, leaves the run without a mark.
    #[test]
    fn what_a_script_loads_is_read_with_it() {
        let dir = folder("modules");
        std::fs::create_dir_all(dir.join("lib")).unwrap();
        std::fs::write(dir.join("config.py"), "import lib.paths\nOUT = lib.paths.ROOT\n").unwrap();
        std::fs::write(dir.join("lib/paths.py"), "ROOT = 'trial'\n").unwrap();
        std::fs::write(dir.join("paths.R"), "source('more.R')").unwrap();
        std::fs::write(dir.join("more.R"), "out <- 'trial'").unwrap();
        let read = |python: bool, code: &str| with_loaded(python, one(code), &dir.join("run/a"), &dir).map(|all| all.into_iter().skip(1).map(|(n, _)| n).collect::<Vec<_>>());
        let modules = [dir.join("config.py").display().to_string(), dir.join("lib/paths.py").display().to_string()];
        for code in ["import os\nimport config\nos.remove(config.OUT)", "import config as cfg", "if firm:\n    from config import OUT"] {
            assert_eq!(read(true, code).unwrap(), modules, "{code}");
        }
        assert_eq!(read(false, "source('paths.R')").unwrap(), ["paths.R", "more.R"]);
        // A package's own code runs before its module's.
        assert_eq!(read(true, "import lib.paths").unwrap(), modules[1..]);
        std::fs::write(dir.join("lib/__init__.py"), "OUT = 'trial'\n").unwrap();
        assert_eq!(read(true, "import lib.paths").unwrap(), [dir.join("lib/__init__.py").display().to_string(), modules[1].clone()]);
        assert!(read(false, "d <- filter(d, source == 'a')\nlibrary(dplyr)").unwrap().is_empty());
        for code in ["import os, sys\nsys.path.insert(0, 'src')\nimport paths", "from . import paths", "m = importlib.import_module('paths_' + who)", "exec(open('paths.py').read())"] {
            assert_eq!(read(true, code), None, "{code}");
        }
        for code in ["source(file.path(d, 'x.R'))", "source('gone.R')", "walk(list.files('R', full.names = TRUE), source)", "lapply(files, source, local = TRUE)", "eval(parse('paths.R'))",
                     "devtools::load_all()", "targets::tar_source()", "box::use(./paths)", "rmarkdown::render('report.Rmd')", "quarto::quarto_render(doc)", "knitr::knit('report.Rmd')"] {
            assert_eq!(read(false, code), None, "{code}");
        }
        std::fs::write(dir.join("config.py"), [0xff, 0xfe, 0x00]).unwrap();
        assert_eq!(read(true, "import config"), None);
    }
}
