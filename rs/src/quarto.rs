//! `corral preview [FILE]`: Quarto's preview of a document (.qmd, .Rmd, .md, .ipynb) in
//! the browser, rendered again each time you save it. `corral render [FILE]`: the
//! finished document, in the formats it names (or --to), in the terminal it runs from
//! or, from the palette and the editor, in a popup. Quarto renders in processes of its
//! own, apart from the consoles you share with your agent, so the document comes out the
//! same each time. It runs in a tab of the workspace named quarto, where its messages
//! and errors show; `--stop` closes that tab. Corral doesn't install Quarto.
//!
//! The tab runs `corral _preview FILE`, which starts `quarto preview` and opens the
//! address it prints in the browser, as Mirador opens (WSL, macOS and Linux alike).
//! A document with Python chunks and no R ones renders with the Python and packages of
//! Corral's Python console, plus what Quarto needs to run them (nbclient, ipykernel, pyyaml),
//! through uv as the console does; one with R chunks, with the R the console runs.
//!
//! Rendering runs the document's code, so your security profile applies to it as to
//! `corral eval`: an agent starting a preview waits for your approval when its rules say
//! so, and Quarto renders again only what they let run. Quarto doesn't watch the file
//! (--no-watch-inputs); `_preview` does, and after each save whose new code nothing asks
//! about, or that you approved, asks Quarto to render (its /quarto-render/ address).

use crate::i18n::tr;
use crate::json::{obj, Value};
use crate::{env, herdr};
use std::collections::HashSet;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The label of the tab the preview runs in.
const TAB: &str = "quarto";

/// The documents Quarto previews and renders.
const KINDS: [&str; 5] = ["qmd", "Rmd", "rmd", "md", "ipynb"];

/// What Quarto does with a document: preview it in the browser, or render the finished
/// file.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Job {
    Preview,
    Render,
}

impl Job {
    /// Its name in the audit log (as the entry's lang) and in the popup's request.
    fn id(self) -> &'static str {
        match self {
            Job::Preview => "preview",
            Job::Render => "render",
        }
    }
}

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
    let file = document(files.first(), Job::Preview, false)?;
    let shown = file.display().to_string();
    // An agent's preview runs the document's code: its rules decide first (it exits when
    // they don't let it run). Yours, from the palette, the editor or your terminal, runs.
    let agent = crate::theme::agent_caller();
    // Outside herdr there is no tab to put it in: it runs here.
    let Some(ws) = ws.filter(|_| in_herdr()) else {
        if agent {
            agent_may_run(&file, Job::Preview);
        }
        return run(&file);
    };
    let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let old = running(&ws)?;
    if let Some((_, entry)) = &old {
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
    }
    if agent {
        agent_may_run(&file, Job::Preview);
    }
    // Another document: one preview per workspace. A tab that doesn't close stays its
    // workspace's preview, and says why.
    if let Some((tab, _)) = &old {
        herdr::cli(&["tab", "close", tab])?;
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

/// The document a preview or a render is for: the one named, else the one in the script
/// editor; a document Quarto knows, saved. Quarto must be installed.
fn document(given: Option<&String>, job: Job, save: bool) -> Result<PathBuf, String> {
    if env::which("quarto").is_none() {
        return Err(tr("Quarto isn't installed, and Corral doesn't install it: https://quarto.org/docs/get-started/",
                      "Quarto no está instalado, y Corral no lo instala: https://quarto.org/docs/get-started/").into());
    }
    let none = match job {
        Job::Preview => tr("no document to preview: open it in the script editor, or name it (corral preview report.qmd)",
                           "no hay documento para la vista previa: ábrelo en el editor de scripts, o nómbralo (corral preview informe.qmd)"),
        Job::Render => tr("no document to render: open it in the script editor, or name it (corral render report.qmd)",
                          "no hay documento para renderizar: ábrelo en el editor de scripts, o nómbralo (corral render informe.qmd)"),
    };
    let file = match given {
        Some(f) => std::path::absolute(f).map_err(|e| format!("{f}: {e}"))?,
        None => crate::workspace::editor_file(save)?.ok_or(none)?,
    };
    let shown = file.display().to_string();
    if !previews(&file) {
        return Err(trf!("{shown} isn't a document Quarto renders (.qmd, .Rmd, .md, .ipynb)",
                        "{shown} no es un documento que Quarto renderice (.qmd, .Rmd, .md, .ipynb)"));
    }
    if !file.is_file() {
        return Err(trf!("{shown} doesn't exist (save it first)", "{shown} no existe (guárdalo primero)"));
    }
    Ok(file)
}

/// Run from herdr: a pane of it, the palette, or a command given the workspace. Not a
/// terminal outside it, where the herdr server that runs in the background would put the
/// preview in whatever workspace has the focus.
fn in_herdr() -> bool {
    env::in_herdr() || std::env::var_os("HERDR_WORKSPACE_ID").is_some_and(|w| !w.is_empty()) || !env::plugin_context().is_null()
}

/// A file Quarto previews, by its extension.
pub(crate) fn previews(file: &Path) -> bool {
    file.extension().and_then(|e| e.to_str()).is_some_and(|e| KINDS.contains(&e))
}

/// Where Quarto writes `file`'s HTML: next to it, with its name, unless it is in a project
/// (a _quarto.yml above it) or names its output (output-file). Then where `quarto inspect`
/// says, which can be the project's output folder (a website's _site) or another name;
/// when Quarto can't say, an error, so no older HTML opens in its place.
pub(crate) fn rendered_html(file: &Path) -> Result<PathBuf, String> {
    let in_project = file.ancestors().skip(1).any(|d| ["_quarto.yml", "_quarto.yaml"].iter().any(|n| d.join(n).is_file()));
    let named = std::fs::read_to_string(file).is_ok_and(|t| names_output(file, &t));
    if !in_project && !named {
        return Ok(file.with_extension("html"));
    }
    inspected_html(file).ok_or_else(|| {
        let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        trf!("Quarto couldn't say where {name} puts its HTML (quarto inspect {name}): open the HTML by its own name",
             "Quarto no pudo decir dónde deja {name} su HTML (quarto inspect {name}): abre el HTML por su nombre")
    })
}

/// Does the document's header name its output (output-file, also under format: html:,
/// or inline, format: {html: {output-file: …}})? Only the header, without its comment
/// lines: a text that mentions output-file is no reason to ask Quarto. A mention after a
/// # on a line counts (that # can be in a quoted title): asking Quarto then costs a
/// moment, and it answers right.
fn names_output(file: &Path, text: &str) -> bool {
    header(file, text).lines().any(|l| !l.trim_start().starts_with('#') && l.contains("output-file:"))
}

/// The document's YAML header: the lines between a first `---` and the next `---` or
/// `...`; a notebook's is in its first cell, when raw. Empty without one.
fn header(file: &Path, text: &str) -> String {
    let text = if file.extension().is_some_and(|e| e == "ipynb") {
        let nb = crate::json::parse(text).unwrap_or(Value::Null);
        match nb.get("cells").arr().first() {
            Some(cell) if cell.get("cell_type").str() == Some("raw") => cell_source(cell),
            _ => return String::new(),
        }
    } else {
        text.to_string()
    };
    let mut lines = text.trim_start_matches('\u{feff}').lines().skip_while(|l| l.trim().is_empty());
    if lines.next().map(str::trim_end) != Some("---") {
        return String::new();
    }
    lines.take_while(|l| !matches!(l.trim_end(), "---" | "...")).collect::<Vec<_>>().join("\n")
}

fn inspected_html(file: &Path) -> Option<PathBuf> {
    env::which("quarto")?;
    let dir = folder_of(file);
    let out = Command::new("quarto").arg("inspect").arg(file).current_dir(&dir).stdin(Stdio::null()).stderr(Stdio::null())
        .output().ok().filter(|o| o.status.success())?;
    let info = crate::json::parse(&String::from_utf8_lossy(&out.stdout)).ok()?;
    // Its HTML format: html, or another that writes HTML (revealjs, dashboard).
    let Value::Obj(formats) = info.get("formats") else { return None };
    let html = formats.iter().find(|(k, _)| k == "html")
        .or_else(|| formats.iter().find(|(_, f)| f.get("render").get("output-ext").str() == Some("html")))?;
    let name = html.1.get("pandoc").get("output-file").str()?;
    let project = info.get("project");
    let Some(output_dir) = project.get("config").get("project").get("output-dir").str() else { return Some(dir.join(name)) };
    // Quarto names the project's folder without symlinks: the document's folder too, to find where it sits in it.
    let root = std::fs::canonicalize(project.get("dir").str()?).ok()?;
    let inside = std::fs::canonicalize(&dir).ok()?.strip_prefix(&root).ok()?.to_path_buf();
    Some(root.join(output_dir).join(inside).join(name))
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
        let lang = kernel_language(&crate::json::parse(text).unwrap_or(Value::Null));
        return (lang == "r", lang == "python");
    }
    let chunks = crate::risk::document_code(text);
    (chunks.iter().any(|(e, _)| e == "r"), chunks.iter().any(|(e, _)| e == "python"))
}

/// A notebook's kernel language, lowercase (python when it doesn't say).
fn kernel_language(nb: &Value) -> String {
    nb.get("metadata").get("kernelspec").get("language").str()
        .or_else(|| nb.get("metadata").get("language_info").get("name").str()).unwrap_or("python").to_ascii_lowercase()
}

/// The code Quarto may run when it renders `file`, each chunk with its engine: a .qmd's
/// or .Rmd's chunks and inline code; nothing of a .md, which Quarto only converts (its
/// markdown engine claims every .md); a notebook's code cells and the inline code of its
/// language in its text cells (`{python} x`). Quarto runs those only when the notebook,
/// its folder or its project asks for it (execute: enabled: true, in YAML that can say
/// it many ways), so Corral judges them always.
fn runs(file: &Path, text: &str) -> Vec<(String, String)> {
    match file.extension().and_then(|e| e.to_str()) {
        Some("md") => Vec::new(),
        Some("ipynb") => notebook_code(text),
        _ => crate::risk::document_code(text),
    }
}

fn notebook_code(text: &str) -> Vec<(String, String)> {
    let nb = crate::json::parse(text).unwrap_or(Value::Null);
    let lang = kernel_language(&nb);
    let mut out = Vec::new();
    for cell in nb.get("cells").arr() {
        match cell.get("cell_type").str() {
            Some("code") => out.push((lang.clone(), cell_source(cell))),
            Some("markdown") => {
                let mut inline = Vec::new();
                for line in cell_source(cell).lines() {
                    crate::risk::inline_code(line, &mut inline);
                }
                out.extend(inline.into_iter().filter(|(e, _)| *e == lang));
            }
            _ => {}
        }
    }
    out
}

/// What a save changed that Quarto renders: a notebook's cells as written, without the
/// outputs Quarto writes back into the notebook each time it runs it; any other
/// document's text.
fn written(file: &Path, text: &str) -> String {
    if file.extension().is_none_or(|e| e != "ipynb") {
        return text.to_string();
    }
    let nb = crate::json::parse(text).unwrap_or(Value::Null);
    nb.get("cells").arr().iter().map(|c| format!("{}\0{}", c.get("cell_type").str().unwrap_or(""), cell_source(c))).collect::<Vec<_>>().join("\0\0")
}

/// A notebook cell's text, kept as one string or as a list of lines.
fn cell_source(cell: &Value) -> String {
    match cell.get("source") {
        Value::Arr(lines) => lines.iter().filter_map(|l| l.str()).collect(),
        other => other.str().unwrap_or("").to_string(),
    }
}

/// Each chunk with the imports of the Python chunks before it, which it runs after.
fn with_imports(chunks: Vec<(String, String)>) -> Vec<(String, String, String)> {
    let before = crate::risk::imports_before(&chunks);
    chunks.into_iter().zip(before).map(|((e, c), b)| (e, c, b)).collect()
}

/// The folder a document renders in: its own.
fn folder_of(file: &Path) -> PathBuf {
    file.parent().map(Path::to_path_buf).unwrap_or_else(env::home)
}

/// Who approves code run for a document in `dir`, by the settings and that folder's
/// project profile: on, balanced, ask or off; a sensitive project always asks.
fn access_for(dir: &Path) -> &'static str {
    let rules = crate::profile::folder_rules(dir);
    if rules.sensitive && rules.access != "off" { "ask" } else { rules.access }
}

/// What in a chunk is high risk, by the balanced profile, run from the document's folder
/// (where the scripts it runs are found) after the imports `before` it. No file counts
/// as there before: a render writes its outputs again each time.
fn asking(engine: &str, code: &str, before: &str, dir: &Path) -> Vec<String> {
    let place = crate::risk::Place { folder: Some(dir), since: None };
    crate::risk::chunk_reasons(engine, &format!("{before}{code}"), place).into_iter().filter(|r| r.asks).map(|r| r.text).collect()
}

/// Chunks as the approval popup and the audit log show them: each in its fence.
fn shown_chunks<'a>(chunks: impl Iterator<Item = &'a (String, String)>) -> String {
    chunks.map(|(e, c)| format!("```{{{e}}}\n{}\n```", c.trim_end())).collect::<Vec<_>>().join("\n\n")
}

/// The language the popup names: Python for a document with Python and no R.
fn popup_lang(chunks: &[(String, String)]) -> &'static str {
    let has = |l: &str| chunks.iter().any(|(e, _)| e == l);
    if has("python") && !has("r") { "python" } else { "r" }
}

/// One audit line for a preview or a render (its lang): what Quarto may run, and how it
/// came to (decision: allowed, refused, not approved, blocked). `changed`: a change to a
/// running preview, whose author Corral can't tell, so no agent pane.
#[allow(clippy::too_many_arguments)]
fn audit(decision: &str, job: Job, file: &Path, access: &str, code: &str, why: &[String], asked: bool, changed: bool, note: Option<&str>) {
    let pane = if changed { Value::Null } else { std::env::var("HERDR_PANE_ID").ok().map(Value::from).unwrap_or(Value::Null) };
    let mut e = obj(vec![
        ("decision", decision.into()),
        ("lang", job.id().into()),
        ("agent_pane", pane),
        ("workspace", env::current_workspace().map(Value::from).unwrap_or(Value::Null)),
        ("access", access.into()),
        ("file", file.display().to_string().into()),
        ("code", code.into()),
    ]);
    if !why.is_empty() {
        e.set("why", Value::Arr(why.iter().map(|w| Value::from(w.as_str())).collect()));
    }
    if asked {
        e.set("asked", true.into());
    }
    if changed {
        e.set("changed", true.into());
    }
    if let Some(n) = note {
        e.set("note", n.into());
    }
    crate::audit::record(e);
}

/// Each reason once, in the order found.
fn once(reasons: impl Iterator<Item = String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for r in reasons {
        if !out.contains(&r) {
            out.push(r);
        }
    }
    out
}

/// An agent starting a preview or a render has Quarto run the document's code, so its
/// rules apply as to `corral eval`: on runs it, off refuses, balanced asks only about what
/// is high risk, and ask (or a sensitive project) always asks. When they don't let it run,
/// it says why and exits as `corral eval` does (3); nothing started. The popup can wait
/// minutes: when the document or a script it runs changed meanwhile, it asks again.
fn agent_may_run(file: &Path, job: Job) {
    let dir = folder_of(file);
    // Why a document asks, and the scripts it runs as they are.
    let judge = |text: &str| crate::risk::with_scripts_read(|| once(with_imports(runs(file, text)).iter().flat_map(|(e, c, b)| asking(e, c, b, &dir))));
    // What the agent is told: its rules are off; you refused, with your reason after it;
    // you refused, without one.
    let (off, refused, again) = match job {
        Job::Preview => (
            tr("[corral] agents can't run code here (corral config agents off), and Quarto's preview runs the document's code: it didn't start. Ask the user to preview it from the palette.",
               "[corral] los agentes no pueden ejecutar código aquí (corral config agents off), y la vista previa de Quarto ejecuta el código del documento: no partió. Pídele al usuario que la abra desde la paleta."),
            tr("[corral] the user refused to let Quarto run this document's code: the preview didn't start. They said why; take it into account:",
               "[corral] el usuario no dejó que Quarto ejecutara el código de este documento: la vista previa no partió. Dijo por qué; tenlo en cuenta:"),
            tr("[corral] the user refused to let Quarto run this document's code: the preview didn't start. Don't preview it again unless they ask for it.",
               "[corral] el usuario no dejó que Quarto ejecutara el código de este documento: la vista previa no partió. No la vuelvas a pedir salvo que te lo pida."),
        ),
        Job::Render => (
            tr("[corral] agents can't run code here (corral config agents off), and rendering runs the document's code: it wasn't rendered. Ask the user to render it from the palette.",
               "[corral] los agentes no pueden ejecutar código aquí (corral config agents off), y renderizar ejecuta el código del documento: no se renderizó. Pídele al usuario que lo renderice desde la paleta."),
            tr("[corral] the user refused to let Quarto run this document's code: it wasn't rendered. They said why; take it into account:",
               "[corral] el usuario no dejó que Quarto ejecutara el código de este documento: no se renderizó. Dijo por qué; tenlo en cuenta:"),
            tr("[corral] the user refused to let Quarto run this document's code: it wasn't rendered. Don't render it again unless they ask for it.",
               "[corral] el usuario no dejó que Quarto ejecutara el código de este documento: no se renderizó. No lo vuelvas a renderizar salvo que te lo pida."),
        ),
    };
    loop {
        let text = std::fs::read_to_string(file).unwrap_or_default();
        let chunks = runs(file, &text);
        if chunks.is_empty() {
            return; // Quarto runs none of it
        }
        let access = access_for(&dir);
        let code = shown_chunks(chunks.iter());
        let (why, scripts) = judge(&text);
        match access {
            "on" => return audit("allowed", job, file, access, &code, &[], false, false, None),
            "balanced" if why.is_empty() => return audit("allowed", job, file, access, &code, &[], false, false, None),
            "off" => {
                audit("blocked", job, file, access, &code, &[], false, false, None);
                println!("{off}");
                std::process::exit(3);
            }
            _ => {}
        }
        let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        match crate::eval::approve_render(&name, &code, popup_lang(&chunks), &why, false, job == Job::Render) {
            Ok(crate::eval::Approval::Refused(note)) => {
                audit("refused", job, file, access, &code, &why, true, false, note.as_deref());
                match &note {
                    Some(n) => {
                        println!("{refused}");
                        println!("[corral] \"{n}\"");
                    }
                    None => println!("{again}"),
                }
                std::process::exit(3);
            }
            Ok(_) => {
                let now = std::fs::read_to_string(file).unwrap_or_default();
                if now == text && judge(&now).1 == scripts {
                    return audit("allowed", job, file, access, &code, &why, true, false, None);
                }
                audit("allowed", job, file, access, &code, &why, true, false, Some("changed while the popup waited: asked again"));
            }
            Err(e) => {
                audit("not approved", job, file, access, &code, &why, true, false, None);
                println!("[corral] {e}");
                std::process::exit(3);
            }
        }
    }
}

/// What Quarto's preview may render without asking, while it runs: each chunk as it was
/// when the preview started (you started it, or approved it for the agent that did) or
/// as you approved it since, keyed with what the profile found in it then and the
/// scripts it read, so a chunk whose scripts change is judged again.
struct Gate {
    file: PathBuf,
    dir: PathBuf,
    accepted: HashSet<String>,
    /// The chunks you refused last, not asked about again while they stay as they are.
    refused: Option<Vec<String>>,
}

impl Gate {
    fn new(file: &Path, text: &str) -> Gate {
        let mut gate = Gate { file: file.to_path_buf(), dir: folder_of(file), accepted: HashSet::new(), refused: None };
        for (e, c, b) in with_imports(runs(file, text)) {
            let (key, _) = gate.key(&e, &c, &b);
            gate.accepted.insert(key);
        }
        gate
    }

    fn key(&self, engine: &str, code: &str, before: &str) -> (String, Vec<String>) {
        let (asks, scripts) = crate::risk::with_scripts_read(|| asking(engine, code, before, &self.dir));
        (format!("{engine}\0{code}\0{}\0{}", asks.join("\0"), scripts.join("\0")), asks)
    }

    /// Whether Quarto may render the document as `text` has it: yes when none of its new
    /// code is high risk, or you approved it in the popup; otherwise what to say in the tab.
    /// With your rules on `on`, nothing asks.
    fn allows(&mut self, text: &str) -> Result<(), String> {
        let access = access_for(&self.dir);
        let Some(New { keys, why, chunks: new }) = self.new_code(text, access) else { return Ok(()) };
        let name = self.file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if self.refused.as_ref() == Some(&keys) {
            return Err(trf!("Corral: not rendered, {name} still has the code you refused; change it, or stop the preview and start it again",
                            "Corral: no se renderizó, {name} sigue con el código que rechazaste; cámbialo, o detén la vista previa y vuelve a iniciarla"));
        }
        println!("\n{}", trf!("Corral: {name} has new code your security profile asks about ({}); Quarto renders it once you approve it in the popup",
                              "Corral: {name} tiene código nuevo por el que pregunta tu perfil de seguridad ({}); Quarto lo renderiza cuando lo apruebes en la ventana",
                              why.join("; ")));
        let code = shown_chunks(new.iter());
        match crate::eval::approve_render(&name, &code, popup_lang(&new), &why, true, false) {
            Ok(crate::eval::Approval::Refused(note)) => {
                audit("refused", Job::Preview, &self.file, access, &code, &why, true, true, note.as_deref());
                self.refused = Some(keys);
                Err(tr("Corral: not rendered, you refused it; the browser keeps the last render",
                       "Corral: no se renderizó, lo rechazaste; el navegador mantiene el último render").into())
            }
            Ok(_) => {
                audit("allowed", Job::Preview, &self.file, access, &code, &why, true, true, None);
                self.accepted.extend(keys);
                self.refused = None;
                Ok(())
            }
            Err(e) => {
                audit("not approved", Job::Preview, &self.file, access, &code, &why, true, true, None);
                Err(trf!("Corral: not rendered: {e}", "Corral: no se renderizó: {e}"))
            }
        }
    }
}

/// The code in a document that asks before Quarto runs it: its chunks, their keys in the
/// gate, and why they ask.
struct New {
    keys: Vec<String>,
    why: Vec<String>,
    chunks: Vec<(String, String)>,
}

impl Gate {
    /// What in `text` asks: its high-risk chunks not accepted yet. Those that don't ask
    /// are accepted on the way. None when nothing asks, as with your rules on `on`.
    fn new_code(&mut self, text: &str, access: &str) -> Option<New> {
        let mut new = New { keys: Vec::new(), why: Vec::new(), chunks: Vec::new() };
        for (e, c, b) in with_imports(runs(&self.file, text)) {
            let (key, asks) = self.key(&e, &c, &b);
            if access == "on" || asks.is_empty() || self.accepted.contains(&key) {
                self.accepted.insert(key);
            } else {
                new.keys.push(key);
                new.why.extend(asks);
                new.chunks.push((e, c));
            }
        }
        new.keys.sort();
        new.why = once(new.why.into_iter());
        (!new.chunks.is_empty()).then_some(new)
    }
}

/// When the file was last written, and its size: what tells a save.
fn stamp(file: &Path) -> Option<(Option<std::time::SystemTime>, u64)> {
    std::fs::metadata(file).ok().map(|m| (m.modified().ok(), m.len()))
}

/// Watch the document while Quarto previews it, and after each save the gate allows,
/// have Quarto render it again. `seen`: the file as it was when the gate read it;
/// `rendered`: what of it Quarto rendered last (written).
fn watch(file: PathBuf, mut gate: Gate, mut seen: Option<(Option<std::time::SystemTime>, u64)>, mut rendered: String, url: Arc<Mutex<Option<String>>>) {
    let notebook = file.extension().is_some_and(|e| e == "ipynb");
    loop {
        std::thread::sleep(Duration::from_millis(300));
        let now = stamp(&file);
        if now.is_none() || now == seen {
            continue;
        }
        // An editor can write a file in steps: wait until it stays as it is.
        std::thread::sleep(Duration::from_millis(200));
        if stamp(&file) != now {
            continue;
        }
        seen = now;
        let Ok(text) = std::fs::read_to_string(&file) else { continue };
        // Quarto writes a notebook it runs back with the outputs: that isn't a save, and
        // rendering it would write it again.
        let changed = written(&file, &text);
        if notebook && changed == rendered {
            continue;
        }
        if let Err(said) = gate.allows(&text) {
            println!("\n{said}");
            continue;
        }
        // Quarto's address comes with its first render; a save before that waits for it.
        let address = loop {
            if let Some(u) = url.lock().ok().and_then(|u| u.clone()) {
                break u;
            }
            std::thread::sleep(Duration::from_millis(200));
        };
        // The popup can wait minutes: render only what the gate read, still allowed with
        // the scripts it runs as they are now; anything newer is judged first.
        let same = std::fs::read_to_string(&file).ok().as_deref() == Some(text.as_str());
        if !same || gate.new_code(&text, access_for(&gate.dir)).is_some() {
            seen = None;
            continue;
        }
        rendered = changed;
        if let Err(e) = render_again(&address) {
            println!("\n{}", trf!("Corral: couldn't ask Quarto to render again ({e}); stop the preview and start it again",
                                  "Corral: no pude pedirle a Quarto que renderice de nuevo ({e}); detén la vista previa y vuelve a iniciarla"));
        }
    }
}

/// Ask Quarto's preview server to render the document again, at its /quarto-render/
/// address (RStudio asks the same way); the browser reloads when it's done.
fn render_again(url: &str) -> Result<(), String> {
    use std::net::{TcpStream, ToSocketAddrs};
    let host = url.strip_prefix("http://").and_then(|r| r.split('/').next()).filter(|h| !h.is_empty())
        .ok_or_else(|| url.to_string())?;
    let addresses: Vec<_> = host.to_socket_addrs().map_err(|e| e.to_string())?.collect();
    // net: local: Quarto's own preview server, on this machine
    let mut s = addresses.iter().find_map(|a| TcpStream::connect_timeout(a, Duration::from_secs(2)).ok())
        .ok_or_else(|| trf!("nothing answers at {host}", "nada responde en {host}"))?;
    let _ = s.set_read_timeout(Some(Duration::from_secs(10)));
    write!(s, "GET /quarto-render/ HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n").map_err(|e| e.to_string())?;
    let mut head = [0u8; 64];
    let n = s.read(&mut head).map_err(|e| e.to_string())?;
    let head = String::from_utf8_lossy(&head[..n]);
    let status = head.lines().next().unwrap_or("").to_string();
    if status.split_whitespace().nth(1) == Some("200") { Ok(()) } else { Err(status) }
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
    let seen = stamp(&file);
    let text = std::fs::read_to_string(&file).map_err(|e| format!("{}: {e}", file.display()))?;
    let dir = folder_of(&file);
    let mut cmd = command(&file, &dir, languages(&file, &text), Job::Preview, None);
    cmd.current_dir(&dir).stdin(Stdio::null()).stdout(Stdio::inherit()).stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| trf!("couldn't start Quarto: {e}", "no pude iniciar Quarto: {e}"))?;
    // Ctrl+C in the tab stops Quarto; this one stays to say so (after starting Quarto,
    // so Quarto doesn't inherit it).
    // SAFETY: setting a signal disposition to "ignore" for this process only.
    unsafe {
        signal(SIGINT, SIG_IGN);
    }
    // Quarto renders again only when Corral asks, after each save your rules let run.
    let address: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    {
        let (file, gate, rendered, address) = (file.clone(), Gate::new(&file, &text), written(&file, &text), address.clone());
        std::thread::spawn(move || watch(file, gate, seen, rendered, address));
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
                    if let Ok(mut a) = address.lock() {
                        *a = Some(url.clone());
                    }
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

/// The command that previews or renders `file` (in the format `to`, else the ones it
/// names): Quarto, through uv with the console's Python when the document runs Python and
/// not R, and with the console's R when there is one.
fn command(file: &Path, dir: &Path, (r, python): (bool, bool), job: Job, to: Option<&str>) -> Command {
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
    match job {
        // Corral watches the file, and has Quarto render after a save your rules let run.
        Job::Preview => {
            c.arg("preview").arg(file).arg("--no-browser").arg("--no-watch-inputs");
        }
        Job::Render => {
            c.arg("render").arg(file);
            if let Some(to) = to {
                c.args(["--to", to]);
            }
        }
    }
    // The R the console runs (one chosen with rig), unless you named Quarto's own.
    if std::env::var_os("QUARTO_R").is_none() {
        if let Some(rscript) = crate::versions::rscript() {
            c.env("QUARTO_R", rscript);
        }
    }
    c
}

fn render_usage() -> &'static str {
    tr("usage: corral render [FILE] [--to FORMAT] [--popup]", "uso: corral render [ARCHIVO] [--to FORMATO] [--popup]")
}

/// A format Quarto knows by name: html, pdf, docx, gfm, revealjs, commonmark+footnotes…
fn format_name(to: &str) -> bool {
    to.starts_with(|c: char| c.is_ascii_alphanumeric()) && to.chars().all(|c| c.is_ascii_alphanumeric() || "-_+".contains(c))
}

/// `corral render [FILE] [--to FORMAT] [--popup]`: the finished document, written by
/// Quarto where it says (next to the document, or the project's output folder), in the
/// formats it names or in FORMAT. It runs here, with Quarto's messages, failing when it fails;
/// with --popup, as the palette and the editor run it, in a popup over herdr. An agent's
/// render runs the document's code, so its rules decide first, as for a preview.
pub fn render(args: &[String]) -> Result<(), String> {
    if env::wants_help(args) {
        println!("{}", render_usage());
        return Ok(());
    }
    let (mut files, mut to, mut popup) = (Vec::new(), None::<String>, false);
    let mut rest = args.iter();
    while let Some(a) = rest.next() {
        match a.as_str() {
            "--popup" => popup = true,
            "--to" => to = Some(rest.next().ok_or(render_usage())?.clone()),
            o if o.starts_with("--to=") => to = Some(o["--to=".len()..].to_string()),
            o if o.starts_with("--") => return Err(trf!("unknown option {o}\n{}", "opción desconocida {o}\n{}", render_usage())),
            f => files.push(f.to_string()),
        }
    }
    if files.len() > 1 {
        return Err(render_usage().into());
    }
    if let Some(t) = to.as_deref().filter(|t| !format_name(t)) {
        return Err(trf!("{t} isn't a format's name (html, pdf, docx…)", "{t} no es el nombre de un formato (html, pdf, docx…)"));
    }
    // A person's render saves the document in the editor first; an agent's renders the
    // file as it is on disk, without touching what the person hasn't saved.
    let agent = crate::theme::agent_caller();
    let file = document(files.first(), Job::Render, !agent)?;
    if agent {
        agent_may_run(&file, Job::Render);
    }
    if popup && in_herdr() {
        let shown = file.display().to_string();
        crate::vars::open_popup("render", &[("CORRAL_RENDER_FILE", &shown), ("CORRAL_RENDER_TO", to.as_deref().unwrap_or(""))])?;
        return Ok(());
    }
    // An agent whose rules keep results from it gets only how it went: Quarto's messages
    // and the document hold them.
    let rules = crate::profile::folder_rules(&folder_of(&file));
    let kept = agent && (rules.sensitive || rules.output != "full");
    render_here(&file, to.as_deref(), kept.then_some(if rules.sensitive { "structure" } else { rules.output }))
}

/// `corral _render`, in the popup the palette and the editor open: Quarto's render of
/// CORRAL_RENDER_FILE (in CORRAL_RENDER_TO, when set), its messages as they come, until
/// Enter closes it.
pub fn render_popup(_args: &[String]) -> Result<(), String> {
    let file = PathBuf::from(std::env::var("CORRAL_RENDER_FILE").map_err(|_| tr("CORRAL_RENDER_FILE is missing", "falta CORRAL_RENDER_FILE"))?);
    let to = std::env::var("CORRAL_RENDER_TO").ok().filter(|t| !t.is_empty());
    let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    println!("{}\n", trf!("Quarto renders {name}…", "Quarto renderiza {name}…"));
    let done = render_here(&file, to.as_deref(), None);
    let close = tr("Enter closes this window", "Enter cierra esta ventana");
    match &done {
        Ok(()) => println!("\n{}", trf!("Done; {close}.", "Listo; {close}.")),
        Err(e) => println!("\n{e}\n{close}."),
    }
    let mut line = String::new();
    let _ = std::io::stdin().read_line(&mut line);
    Ok(())
}

/// Quarto's render of `file`, here: its messages as they come, and Err when it fails. With
/// `kept` (the agent's output rule that keeps results from it), only where the finished
/// document went, or that it failed.
fn render_here(file: &Path, to: Option<&str>, kept: Option<&str>) -> Result<(), String> {
    let text = std::fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let dir = folder_of(file);
    let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut cmd = command(file, &dir, languages(file, &text), Job::Render, to);
    cmd.current_dir(&dir).stdin(Stdio::null());
    let Some(rule) = kept else {
        let status = cmd.status().map_err(|e| trf!("couldn't start Quarto: {e}", "no pude iniciar Quarto: {e}"))?;
        return if status.success() { Ok(()) } else { Err(trf!("Quarto couldn't render {name} ({status})", "Quarto no pudo renderizar {name} ({status})")) };
    };
    cmd.stdout(Stdio::null()).stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| trf!("couldn't start Quarto: {e}", "no pude iniciar Quarto: {e}"))?;
    let mut created = Vec::new();
    if let Some(err) = child.stderr.take() {
        for line in BufReader::new(err).lines().map_while(Result::ok) {
            if let Some(out) = strip_ansi(&line).trim().strip_prefix("Output created:") {
                // As Quarto prints it, relative to its folder: from there, for whoever reads it.
                created.push(dir.join(out.trim()).display().to_string());
            }
        }
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    if !status.success() {
        return Err(trf!("Quarto couldn't render {name} ({status}); your rules (agent_output {rule}) keep its messages from you, since they can hold the results: ask the user to render it from the palette, where they see why",
                        "Quarto no pudo renderizar {name} ({status}); tus reglas (agent_output {rule}) te ocultan sus mensajes, que pueden tener los resultados: pídele al usuario que lo renderice desde la paleta, donde ve por qué"));
    }
    let wrote = if created.is_empty() { name.clone() } else { created.join(", ") };
    println!("{}", trf!("[corral] Quarto rendered {name}: {wrote}. Your rules (agent_output {rule}) keep the results from you: don't open it; tell the user where it is.",
                        "[corral] Quarto renderizó {name}: {wrote}. Tus reglas (agent_output {rule}) te ocultan los resultados: no lo abras; dile al usuario dónde quedó."));
    Ok(())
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

    /// A render names the formats Quarto knows, and nothing a shell or Quarto would read
    /// as more: an option, a path, a space.
    #[test]
    fn a_render_takes_a_formats_name() {
        for ok in ["html", "pdf", "docx", "gfm", "revealjs", "commonmark+footnotes", "beamer-x_1"] {
            assert!(format_name(ok), "{ok}");
        }
        for bad in ["", "--output", "-pdf", "../x", "pdf docx", "html;rm", "+html"] {
            assert!(!format_name(bad), "{bad}");
        }
    }

    /// The preview watches nothing itself (Corral asks it to render); a render writes the
    /// document, in the format asked for.
    #[test]
    fn quarto_is_asked_to_preview_or_to_render() {
        let args = |job, to| command(Path::new("/p/report.qmd"), Path::new("/p"), (true, false), job, to)
            .get_args().map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>();
        assert_eq!(args(Job::Preview, None), ["preview", "/p/report.qmd", "--no-browser", "--no-watch-inputs"]);
        assert_eq!(args(Job::Render, None), ["render", "/p/report.qmd"]);
        assert_eq!(args(Job::Render, Some("pdf")), ["render", "/p/report.qmd", "--to", "pdf"]);
    }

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
    fn quarto_runs_a_documents_chunks_and_a_notebooks_cells_not_a_markdown_files() {
        let doc = "```{r}\nx <- 1\n```\nThe mean is `r mean(x)`.\n```{python}\ny = 2\n```\n";
        let engines = |f: &str, t: &str| runs(Path::new(f), t).into_iter().map(|(e, _)| e).collect::<Vec<_>>();
        assert_eq!(engines("a.qmd", doc), ["r", "python", "r"]);
        assert_eq!(engines("a.Rmd", doc), ["r", "python", "r"]);
        assert!(engines("notes.md", doc).is_empty());
        // A notebook's cells, whatever its front matter says: its folder or project can
        // have Quarto run them too.
        let nb = |raw: &str| format!(r#"{{"metadata": {{"kernelspec": {{"language": "python"}}}}, "cells": [
            {{"cell_type": "raw", "source": ["---\n", "{raw}\n", "---\n"]}},
            {{"cell_type": "code", "source": ["import os\n", "x = 1\n"]}},
            {{"cell_type": "markdown", "source": "Next is `{{python}} x + 1`, not `{{r}} y`."}}]}}"#);
        // Its text cells' inline code in its language runs too.
        let both = [("python".to_string(), "import os\nx = 1\n".to_string()), ("python".to_string(), "x + 1\n".to_string())];
        for raw in ["title: A", "execute:\n  enabled: true # always", "execute: {enabled: true}"] {
            assert_eq!(runs(Path::new("a.ipynb"), &nb(raw)), both, "{raw}");
        }
        // A document's inline code, in each language.
        assert_eq!(runs(Path::new("a.qmd"), "Rows `r nrow(d)`, status `{python} s`, `{r}\tn`.\n"),
                   [("r".to_string(), "nrow(d)\nn\n".to_string()), ("python".to_string(), "s\n".to_string())]);
    }

    #[test]
    fn only_the_header_names_the_output() {
        let named = |f: &str, t: &str| names_output(Path::new(f), t);
        assert!(named("a.qmd", "---\ntitle: A\noutput-file: published.html\n---\nText\n"));
        assert!(named("a.qmd", "\n---\nformat:\n  html:\n    output-file: p.html\n...\n"));
        assert!(named("a.qmd", "---\nformat: {html: {output-file: p.html}}\n---\n"));
        assert!(named("a.qmd", "---\nformat: {html: {title: \"Report #1\", output-file: p.html}}\n---\n"));
        // Text that mentions it, a header that doesn't, or a commented line: no.
        assert!(!named("notes.md", "# Notes\n\nUse output-file: to rename a document.\n"));
        assert!(!named("a.qmd", "---\ntitle: A\n---\noutput-file: in the text\n"));
        assert!(!named("a.qmd", "---\n# output-file: x.html\n---\n"));
        // A notebook: its first cell, when raw.
        let nb = |first: &str| format!(r#"{{"cells": [{first}, {{"cell_type": "markdown", "source": "output-file: in the text"}}]}}"#);
        assert!(named("a.ipynb", &nb(r#"{"cell_type": "raw", "source": ["---\n", "output-file: p.html\n", "---\n"]}"#)));
        assert!(!named("a.ipynb", &nb(r##"{"cell_type": "markdown", "source": "# A"}"##)));
    }

    #[test]
    fn quartos_outputs_written_back_into_a_notebook_are_not_a_save() {
        let nb = |code: &str, outputs: &str| format!(r#"{{"metadata": {{}}, "cells": [
            {{"cell_type": "code", "execution_count": 3, "metadata": {{}}, "outputs": [{outputs}], "source": ["{code}"]}}]}}"#);
        let before = written(Path::new("a.ipynb"), &nb("x = 1", ""));
        assert_eq!(written(Path::new("a.ipynb"), &nb("x = 1", r#"{"output_type": "stream", "text": "1"}"#)), before);
        assert_ne!(written(Path::new("a.ipynb"), &nb("x = 2", "")), before);
        // Another document's text is what it is.
        assert_eq!(written(Path::new("a.qmd"), "x"), "x");
    }

    #[test]
    fn a_running_preview_asks_only_about_new_high_risk_code() {
        let file = Path::new("/nowhere/report.qmd");
        let start = "# Report\n\n```{r}\nd <- read.csv('data.csv')\nsummary(d)\n```\n";
        let mut gate = Gate::new(file, start);
        // Text, and code that only analyses: Quarto renders them.
        assert!(gate.new_code(&start.replace("Report", "Sales"), "balanced").is_none());
        let more = format!("{start}\n```{{r}}\nplot(d)\n```\n");
        assert!(gate.new_code(&more, "balanced").is_none());
        // A chunk that reaches the network asks, every time until it is approved.
        let risky = format!("{more}\n```{{r}}\ndownload.file('https://example.com/x.csv', 'x.csv')\n```\n");
        let new = gate.new_code(&risky, "balanced").expect("the download should ask");
        assert!(new.why.iter().any(|w| w.contains("download.file")), "{:?}", new.why);
        assert_eq!(new.chunks.len(), 1);
        assert!(gate.new_code(&risky, "balanced").is_some());
        // Approved, it renders again without asking; changed, it asks again.
        gate.accepted.extend(new.keys);
        assert!(gate.new_code(&risky, "balanced").is_none());
        assert!(gate.new_code(&risky.replace("x.csv'", "y.csv'"), "balanced").is_some());
        // With your rules on `on`, nothing asks.
        assert!(gate.new_code(&risky.replace("example.com", "example.org"), "on").is_none());
    }

    #[test]
    fn a_running_preview_reads_python_chunks_together_and_the_scripts_they_run() {
        // Python's chunks share one session: an import in one names what a later one calls.
        let file = Path::new("/nowhere/report.qmd");
        let start = "```{python}\nfrom urllib.request import urlretrieve\n```\n\n```{python}\nx = 1\n```\n";
        let mut gate = Gate::new(file, start);
        let fetch = start.replace("x = 1", "urlretrieve('https://example.com/a.csv', 'a.csv')");
        let new = gate.new_code(&fetch, "balanced").expect("the download should ask");
        assert!(new.why.iter().any(|w| w.contains("urllib.request.urlretrieve")), "{:?}", new.why);
        // A script a chunk runs, approved, then changed: what the profile finds in it reads
        // the same, and it asks again.
        let dir = std::env::temp_dir().join(format!("corral-quarto-{}-scripts", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("clean.R"), "unlink('tmp', recursive = TRUE)\n").unwrap();
        let doc = "```{r}\nsource('clean.R')\n```\n";
        let mut gate = Gate::new(&dir.join("report.qmd"), doc);
        assert!(gate.new_code(doc, "balanced").is_none());
        std::fs::write(dir.join("clean.R"), "unlink('data', recursive = TRUE)\n").unwrap();
        let new = gate.new_code(doc, "balanced").expect("the changed script should ask");
        assert!(new.why.iter().any(|w| w.contains("unlink (clean.R)")), "{:?}", new.why);
        let _ = std::fs::remove_dir_all(&dir);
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
