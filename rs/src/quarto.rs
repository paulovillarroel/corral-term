//! `corral preview [FILE]`: Quarto's preview of a document (.qmd, .Rmd, .md, .ipynb) in
//! the browser, rendered again each time you save it. Quarto renders in processes of its
//! own, apart from the consoles you share with your agent, so the document comes out the
//! same each time. It runs in a tab of the workspace named quarto, where its messages
//! and errors show; `--stop` closes that tab. Corral doesn't install Quarto.
//!
//! The tab runs `corral _preview FILE`, which starts `quarto preview` and opens the
//! address it prints in the browser, as Mirador opens (WSL, macOS and Linux alike).
//! A document with Python chunks and no R ones renders with the Python and packages of
//! Corral's Python console, plus what Quarto needs to run them (nbclient, ipykernel, pyyaml),
//! through uv as the console does; one with R chunks, with the R the console runs.

use crate::i18n::tr;
use crate::json::{obj, Value};
use crate::{env, herdr};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The label of the tab the preview runs in.
const TAB: &str = "quarto";

/// The documents Quarto previews.
const KINDS: [&str; 5] = ["qmd", "Rmd", "rmd", "md", "ipynb"];

/// What Quarto needs to run Python chunks, on top of the console's packages: it checks
/// for jupyter_core, nbformat, nbclient and ipykernel (nbclient brings the first two),
/// and its own runner reads YAML.
const QUARTO_PYTHON: [&str; 3] = ["nbclient", "ipykernel", "pyyaml"];

fn usage() -> &'static str {
    tr("usage: corral preview [FILE] [--stop]", "uso: corral preview [ARCHIVO] [--stop]")
}

/// Where each workspace's preview is: its tab and pane, the document, and the address
/// once Quarto has printed it.
fn previews_file() -> PathBuf {
    env::state_dir().join("previews.json")
}

/// previews.json, read and changed under a lock: two workspaces changing their entries
/// at once both keep theirs, and nobody reads it half written. What `change` returns.
fn with_previews<T>(change: impl FnOnce(&mut Value) -> T) -> T {
    use std::os::fd::AsRawFd;
    let path = previews_file();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let lock = std::fs::File::create(path.with_extension("lock")).ok();
    if let Some(l) = &lock {
        // SAFETY: flock on a file we keep open; released when it closes, at the end.
        unsafe {
            crate::eval::flock(l.as_raw_fd(), crate::eval::LOCK_EX);
        }
    }
    let mut all = env::read_json(&path);
    let before = all.to_json();
    let out = change(&mut all);
    if all.to_json() != before {
        env::write_json(&path, &all);
    }
    out
}

pub fn preview(args: &[String]) -> Result<(), String> {
    if env::wants_help(args) {
        println!("{}", usage());
        return Ok(());
    }
    let mut stop = false;
    let mut files = Vec::new();
    for a in args {
        match a.as_str() {
            "--stop" => stop = true,
            o if o.starts_with("--") => return Err(trf!("unknown option {o}\n{}", "opción desconocida {o}\n{}", usage())),
            f => files.push(f.to_string()),
        }
    }
    let ws = env::current_workspace();
    if stop {
        let stopped = match ws.as_deref() {
            Some(ws) => stop_in(ws)?,
            None => false,
        };
        println!("{}", if stopped { tr("Quarto's preview stopped", "la vista previa de Quarto se detuvo") }
                       else { tr("no Quarto preview runs in this workspace", "no hay una vista previa de Quarto en este workspace") });
        return Ok(());
    }
    if files.len() > 1 {
        return Err(usage().into());
    }
    if env::which("quarto").is_none() {
        return Err(tr("Quarto isn't installed, and Corral doesn't install it: https://quarto.org/docs/get-started/",
                      "Quarto no está instalado, y Corral no lo instala: https://quarto.org/docs/get-started/").into());
    }
    let file = match files.first() {
        Some(f) => std::path::absolute(f).map_err(|e| format!("{f}: {e}"))?,
        None => crate::workspace::editor_file().ok_or(tr(
            "no document to preview: open it in the script editor, or name it (corral preview report.qmd)",
            "no hay documento para la vista previa: ábrelo en el editor de scripts, o nómbralo (corral preview informe.qmd)"))?,
    };
    let shown = file.display().to_string();
    if !previews(&file) {
        return Err(trf!("{shown} isn't a document Quarto previews (.qmd, .Rmd, .md, .ipynb)",
                        "{shown} no es un documento que Quarto muestre (.qmd, .Rmd, .md, .ipynb)"));
    }
    if !file.is_file() {
        return Err(trf!("{shown} doesn't exist (save it first)", "{shown} no existe (guárdalo primero)"));
    }
    // Outside herdr there is no tab to put it in: it runs here.
    let Some(ws) = ws.filter(|_| in_herdr()) else { return run(&file) };
    let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if let Some((tab, entry)) = running(&ws)? {
        if entry.get("file").str() == Some(shown.as_str()) {
            // The same document: its preview is there, in the browser again.
            match entry.get("url").str() {
                Some(url) => {
                    crate::plots::open_app_window(url);
                    println!("{}", trf!("the preview of {name}: {url}", "la vista previa de {name}: {url}"));
                }
                None => println!("{}", trf!("the preview of {name} is still starting, in the quarto tab; it opens in the browser when it's ready",
                                           "la vista previa de {name} todavía está partiendo, en la pestaña quarto; se abre en el navegador cuando esté lista")),
            }
            return Ok(());
        }
        // Another document: one preview per workspace. A tab that doesn't close stays its
        // workspace's preview, and says why.
        herdr::cli(&["tab", "close", &tab])?;
    }
    let dir = file.parent().map(Path::to_path_buf).unwrap_or_else(env::home);
    let made = herdr::cli(&["tab", "create", "--workspace", &ws, "--label", TAB, "--cwd", &dir.to_string_lossy(), "--no-focus"])?;
    let tab = made.get("tab").get("tab_id").str().map(String::from);
    let pane = made.get("root_pane").get("pane_id").str().map(String::from);
    let (Some(tab), Some(pane)) = (tab, pane) else {
        return Err(tr("herdr didn't create the quarto tab", "herdr no creó la pestaña quarto").into());
    };
    with_previews(|all| all.set(&ws, obj(vec![("tab", tab.as_str().into()), ("pane", pane.as_str().into()), ("file", shown.as_str().into())])));
    if let Err(e) = herdr::start(&pane, &format!("{} _preview {}", crate::console::program(), env::sh_quote(&shown))) {
        let _ = herdr::cli(&["tab", "close", &tab]);
        forget(&ws);
        return Err(e);
    }
    println!("{}", trf!("Quarto's preview of {name} starts in the quarto tab; it opens in the browser when it's ready, and updates each time you save",
                        "la vista previa de {name} parte en la pestaña quarto; se abre en el navegador cuando esté lista, y se actualiza cada vez que guardas"));
    Ok(())
}

/// Run from herdr: a pane of it, the palette, or a command given the workspace. Not a
/// terminal outside it, where the herdr server that runs in the background would put the
/// preview in whatever workspace has the focus.
fn in_herdr() -> bool {
    env::in_herdr() || std::env::var_os("HERDR_WORKSPACE_ID").is_some_and(|w| !w.is_empty()) || !env::plugin_context().is_null()
}

/// A file Quarto previews, by its extension.
fn previews(file: &Path) -> bool {
    file.extension().and_then(|e| e.to_str()).is_some_and(|e| KINDS.contains(&e))
}

/// The preview of `ws` whose tab is still open: its tab and what previews.json holds.
/// None when there is none; an error when herdr can't say which tabs are open.
fn running(ws: &str) -> Result<Option<(String, Value)>, String> {
    let entry = with_previews(|all| all.get(ws).clone());
    let Some(tab) = entry.get("tab").str().map(String::from) else { return Ok(None) };
    let open = herdr::tabs(ws)?.iter().any(|t| t.get("tab_id").str() == Some(tab.as_str()));
    Ok(open.then_some((tab, entry)))
}

/// Stop the preview of `ws`, closing its tab; false when none runs. A tab herdr didn't
/// close stays noted, for the next --stop.
pub fn stop_in(ws: &str) -> Result<bool, String> {
    let Some((tab, _)) = running(ws)? else { return Ok(false) };
    herdr::cli(&["tab", "close", &tab])?;
    forget(ws);
    Ok(true)
}

fn forget(ws: &str) {
    with_previews(|all| all.remove(ws));
}

/// Change the entry of the preview this pane runs, while it is still its workspace's.
fn update_mine(change: impl FnOnce(&mut Value, &str)) {
    let Some(pane) = env::current_pane() else { return };
    with_previews(|all| {
        let ws = match &*all {
            Value::Obj(items) => items.iter().find(|(_, e)| e.get("pane").str() == Some(pane.as_str())).map(|(ws, _)| ws.clone()),
            _ => None,
        };
        if let Some(ws) = ws {
            change(all, &ws);
        }
    });
}

/// The languages of a document's code: (R, Python). A notebook's is its kernel's.
pub fn languages(file: &Path, text: &str) -> (bool, bool) {
    if file.extension().is_some_and(|e| e == "ipynb") {
        let nb = crate::json::parse(text).unwrap_or(Value::Null);
        let lang = nb.get("metadata").get("kernelspec").get("language").str()
            .or_else(|| nb.get("metadata").get("language_info").get("name").str()).unwrap_or("python").to_ascii_lowercase();
        return (lang == "r", lang == "python");
    }
    let chunks = crate::risk::document_code(text);
    (chunks.iter().any(|(e, _)| e == "r"), chunks.iter().any(|(e, _)| e == "python"))
}

extern "C" {
    fn signal(sig: i32, handler: usize) -> usize;
}
const SIGINT: i32 = 2;
const SIG_IGN: usize = 1;

/// `corral _preview FILE`, in the quarto tab: Quarto's preview of FILE, its messages
/// shown as they come, and the browser opened on the address it prints.
pub fn serve(args: &[String]) -> Result<(), String> {
    let file = PathBuf::from(args.first().ok_or(usage())?);
    print!("\x1b[H\x1b[2J\x1b[3J"); // the command corral typed goes away
    let _ = std::io::stdout().flush();
    run(&file)
}

fn run(file: &Path) -> Result<(), String> {
    let ended = quarto_until_it_ends(file);
    // However it ended, Quarto stopping or never starting, nothing previews now: its tab
    // keeps Quarto's messages until the next preview takes its place or --stop closes it.
    update_mine(|all, ws| {
        let mut entry = all.get(ws).clone();
        entry.remove("file");
        entry.remove("url");
        all.set(ws, entry);
    });
    let status = ended?;
    let again = tr("corral preview (or the palette, ctrl+b space) starts it again",
                   "corral preview (o la paleta, ctrl+b space) la vuelve a iniciar");
    // Ctrl+C stops it as asked; anything else that ends it is Quarto's error, said above.
    if status.success() || status.code() == Some(130) || status.signal() == Some(SIGINT) {
        println!("\n{}", trf!("Quarto's preview ended; {again}", "la vista previa de Quarto terminó; {again}"));
        return Ok(());
    }
    Err(trf!("Quarto's preview ended ({status}); {again}", "la vista previa de Quarto terminó ({status}); {again}"))
}

/// Quarto's preview of `file`, its messages shown as they come and the browser opened
/// on the address it prints, until it ends.
fn quarto_until_it_ends(file: &Path) -> Result<std::process::ExitStatus, String> {
    let file = file.to_path_buf();
    let text = std::fs::read_to_string(&file).map_err(|e| format!("{}: {e}", file.display()))?;
    let dir = file.parent().map(Path::to_path_buf).unwrap_or_else(env::home);
    let mut cmd = command(&file, &dir, languages(&file, &text));
    cmd.current_dir(&dir).stdin(Stdio::null()).stdout(Stdio::inherit()).stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| trf!("couldn't start Quarto: {e}", "no pude iniciar Quarto: {e}"))?;
    // Ctrl+C in the tab stops Quarto; this one stays to say so (after starting Quarto,
    // so Quarto doesn't inherit it).
    // SAFETY: setting a signal disposition to "ignore" for this process only.
    unsafe {
        signal(SIGINT, SIG_IGN);
    }
    let mut opened = false;
    if let Some(err) = child.stderr.take() {
        let mut reader = BufReader::new(err);
        let mut line = Vec::new();
        let mut out = std::io::stderr();
        while reader.read_until(b'\n', &mut line).map(|n| n > 0).unwrap_or(false) {
            let _ = out.write_all(&line);
            let _ = out.flush();
            if !opened {
                if let Some(url) = browse_url(&String::from_utf8_lossy(&line)) {
                    opened = true;
                    update_mine(|all, ws| {
                        let mut entry = all.get(ws).clone();
                        entry.set("url", url.as_str().into());
                        all.set(ws, entry);
                    });
                    crate::plots::open_app_window(&url);
                }
            }
            line.clear();
        }
    }
    child.wait().map_err(|e| e.to_string())
}

/// The command that previews `file`: Quarto, through uv with the console's Python when
/// the document runs Python and not R, and with the console's R when there is one.
fn command(file: &Path, dir: &Path, (r, python): (bool, bool)) -> Command {
    let cfg = env::config();
    let own_python = cfg.get("python_console").str().is_some();
    let mut c = if python && !r && !own_python && env::which("uv").is_some() {
        // net: document-preview: uv fetches what its cache lacks of the console's packages and Quarto's (QUARTO_PYTHON)
        let mut c = Command::new("uv");
        c.arg("run").args(crate::versions::uv_python_args(dir));
        for p in crate::console::PYTHON_PACKAGES.iter().chain(QUARTO_PYTHON.iter()) {
            c.args(["--with", p]);
        }
        c.arg("quarto");
        // The sensitive profile: only what uv's cache has.
        if crate::profile::local_only(Some(dir)) {
            c.env("UV_OFFLINE", "1");
        }
        c
    } else {
        Command::new("quarto")
    };
    c.arg("preview").arg(file).arg("--no-browser");
    // The R the console runs (one chosen with rig), unless you named Quarto's own.
    if std::env::var_os("QUARTO_R").is_none() {
        if let Some(rscript) = crate::versions::rscript() {
            c.env("QUARTO_R", rscript);
        }
    }
    c
}

/// The address in Quarto's "Browse at http://localhost:PORT/" line, its colors taken off.
fn browse_url(line: &str) -> Option<String> {
    let plain = strip_ansi(line);
    let rest = &plain[plain.find("Browse at ")? + "Browse at ".len()..];
    let url = rest.split_whitespace().next()?;
    (url.starts_with("http://localhost:") || url.starts_with("http://127.0.0.1:")).then(|| url.to_string())
}

fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for d in chars.by_ref() {
                    if ('@'..='~').contains(&d) {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_address_is_read_from_quartos_line() {
        let line = "\x1b[32mBrowse at \x1b[39m\x1b[4m\x1b[32mhttp://localhost:6623/\x1b[39m\x1b[24m\n";
        assert_eq!(browse_url(line).as_deref(), Some("http://localhost:6623/"));
        assert_eq!(browse_url("Browse at http://127.0.0.1:4000/doc.html").as_deref(), Some("http://127.0.0.1:4000/doc.html"));
        // Only a local address, and only on that line.
        assert_eq!(browse_url("Browse at https://example.com/"), None);
        assert_eq!(browse_url("Listening on http://127.0.0.1:6623/"), None);
        assert_eq!(browse_url("Watching files for changes"), None);
    }

    #[test]
    fn a_document_runs_r_python_or_both() {
        let qmd = Path::new("a.qmd");
        assert_eq!(languages(qmd, "```{python}\nx = 1\n```\n"), (false, true));
        assert_eq!(languages(qmd, "```{r}\nx <- 1\n```\n```{python}\ny = 2\n```\n"), (true, true));
        // R's inline code counts.
        assert_eq!(languages(qmd, "The mean is `r mean(x)`.\n```{python}\ny = 2\n```\n"), (true, true));
        assert_eq!(languages(qmd, "Only text.\n```r\nshown <- 1\n```\n"), (false, false));
        let nb = Path::new("a.ipynb");
        assert_eq!(languages(nb, r#"{"metadata": {"kernelspec": {"language": "python"}}}"#), (false, true));
        assert_eq!(languages(nb, r#"{"metadata": {"kernelspec": {"language": "R"}}}"#), (true, false));
    }

    #[test]
    fn quarto_previews_documents_only() {
        for f in ["a.qmd", "a.Rmd", "a.rmd", "notes.md", "a.ipynb"] {
            assert!(previews(Path::new(f)), "{f}");
        }
        for f in ["a.R", "a.py", "a.sql", "a", "a.html"] {
            assert!(!previews(Path::new(f)), "{f}");
        }
    }
}
