//! `corral keys` (`ctrl+b space`): every Corral shortcut in one searchable
//! list, Spotlight style, and Enter runs the ones that are actions. The list is
//! read from the real configuration (herdr's keybindings, the plugin's
//! actions, the editor's keys), so a change made by hand or with
//! `corral keys --change` shows up here. The keys of Corral's own screens
//! (console, variables, tables, Mirador) come from the code.
//!
//! `--list` and `--json` print the same list (for people and for agents);
//! `--change ID KEY` rebinds a herdr or editor shortcut.

use crate::env;
use crate::i18n::tr;
use crate::json::{obj, Value};
use crate::term::{clip, out, width, Screen};
use crate::vars::Colors;
use std::path::PathBuf;
use std::os::unix::process::CommandExt;
use std::process::Command;

extern "C" {
    fn setsid() -> i32;
}

const RESET: &str = "\x1b[0m";

/// The palette's groups, in display order: the parts of the IDE, from the layout
/// to the plots, then what you set (security, the agent, appearance) and help. Each
/// entry starts with a category ("Results: …", "Editor: …"), so typing it filters;
/// so does the group's name.
#[derive(Clone, Copy, PartialEq, PartialOrd)]
enum Group {
    Layout,
    Editor,
    Console,
    Vars,
    Table,
    Plots,
    Security,
    Agent,
    Settings,
    Help,
}

impl Group {
    fn name(self) -> &'static str {
        match self {
            Group::Layout => tr("Layouts and panes", "Layouts y paneles"),
            Group::Editor => tr("Script editor", "Editor de scripts"),
            Group::Console => tr("Console (R and Python)", "Consola (R y Python)"),
            Group::Vars => tr("Variables pane", "Panel de variables"),
            Group::Table => tr("Tables (View)", "Tablas (View)"),
            Group::Plots => tr("Plots and Mirador", "Gráficos y Mirador"),
            Group::Security => tr("Security", "Seguridad"),
            Group::Agent => tr("Agent", "Agente"),
            Group::Settings => tr("Appearance and language", "Apariencia e idioma"),
            Group::Help => tr("Help", "Ayuda"),
        }
    }
}

/// Keys herdr itself binds after its prefix (herdr 0.9.5 defaults).
const HERDR_DEFAULTS: &[&str] = &[
    "?", "s", "w", "g", "b", "o", "q", "shift+r", "shift+n", "shift+g", "shift+w", "shift+d", "c", "shift+t", "p",
    "n", "1", "2", "3", "4", "5", "6", "7", "8", "9", "shift+x", "shift+p", "e", "[", "h", "j", "k", "l", "shift+h",
    "shift+j", "shift+k", "shift+l", "tab", "shift+tab", "v", "minus", "x", "z", "r",
];

#[derive(Clone)]
pub struct Entry {
    group: Group,
    keys: Vec<String>,
    desc: String,
    id: String,
    /// Arguments for `corral` (a plugin action: Enter runs it).
    run: Option<(String, Vec<String>)>,
    /// What is in effect is marked: "●", or "● active" on the profile.
    current: &'static str,
}

// --------------------------------------------------------------------------- sources

fn herdr_config_path() -> PathBuf {
    std::env::var_os("HERDR_CONFIG_PATH").map(PathBuf::from).unwrap_or_else(|| env::home().join(".config/herdr/config.toml"))
}

fn fresh_config_path() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| env::home().join(".config")).join("fresh/config.json")
}

/// `name = "value"` or `name = 'value'` on a TOML line, a basic string's escapes read:
/// a command of your own can quote inside (`command = "cd \"$DIR\" && lazygit"`).
fn toml_str(line: &str, name: &str) -> Option<String> {
    let rest = line.trim().strip_prefix(name)?.trim_start().strip_prefix('=')?.trim();
    if let Some(literal) = rest.strip_prefix('\'') {
        return Some(literal[..literal.find('\'')?].to_string());
    }
    let mut out = String::new();
    let mut chars = rest.strip_prefix('"')?.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(out),
            '\\' => match chars.next()? {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                e => out.push(e),
            },
            c => out.push(c),
        }
    }
    None
}

/// How many times `quotes` (`"""` or `'''`) stands on `line` as a multiline string's start or
/// end. In a basic string (`"""`) a backslash escapes the next character, so `\"""` is a quote
/// and two more, not the end.
fn delimiters(line: &str, quotes: &str) -> usize {
    let (b, q) = (line.as_bytes(), quotes.as_bytes());
    let (mut n, mut i) = (0, 0);
    while i < b.len() {
        if b[i] == b'\\' && q[0] == b'"' {
            i += 2;
        } else if b[i..].starts_with(q) {
            n += 1;
            i += q.len();
        } else {
            i += 1;
        }
    }
    n
}

/// Whether a command line of your own runs `program`: herdr's example config opens
/// lazygit with a key of its own (`type = "popup"`), and the palette shows that key.
fn runs(command: &str, program: &str) -> bool {
    command.split(|c: char| c.is_whitespace() || ";&|()'\"".contains(c)).any(|w| w.rsplit('/').next() == Some(program))
}

struct Binding {
    key: String,
    kind: String,
    command: String,
    /// Line of `key = …` in the file.
    key_line: Option<usize>,
    /// Line of `command = …` in the file.
    command_line: Option<usize>,
}

/// A plugin action as it is called now, also when an older Corral wrote its old name into herdr's config.
fn current_command(command: &str) -> String {
    match command {
        "corral.atajos" => "corral.keys",
        "corral.layout-codigo" => "corral.layout-code",
        "corral.tema-dark-2026" => "corral.theme-dark-2026",
        "corral.tema-herdr" => "corral.theme-herdr",
        other => other,
    }
    .to_string()
}

/// herdr's prefix and its `[[keys.command]]` bindings.
fn herdr_bindings(text: &str) -> (String, Vec<Binding>) {
    let mut prefix = "ctrl+b".to_string();
    let mut binds: Vec<Binding> = Vec::new();
    let mut section = String::new();
    // A multiline string ("""…""" or '''…''') being read: its lines are text, not keys or tables.
    let mut multiline: Option<&str> = None;
    for (i, line) in text.lines().enumerate() {
        if let Some(end) = multiline {
            if delimiters(line, end) % 2 == 1 {
                multiline = None;
            }
            continue;
        }
        multiline = ["\"\"\"", "'''"].into_iter().find(|q| delimiters(line, q) % 2 == 1);
        let t = line.trim();
        if t.starts_with('[') {
            section = t.to_string();
            if t == "[[keys.command]]" {
                binds.push(Binding { key: String::new(), kind: String::new(), command: String::new(), key_line: None, command_line: None });
            }
            continue;
        }
        if section == "[keys]" {
            if let Some(p) = toml_str(t, "prefix") {
                prefix = p;
            }
        } else if section == "[[keys.command]]" {
            let Some(b) = binds.last_mut() else { continue };
            if let Some(v) = toml_str(t, "key") {
                b.key = v;
                b.key_line = Some(i);
            } else if let Some(v) = toml_str(t, "type") {
                b.kind = v;
            } else if let Some(v) = toml_str(t, "command") {
                b.command = current_command(&v);
                b.command_line = Some(i);
            }
        }
    }
    (prefix, binds)
}

/// The plugin's actions: id, title and the `corral` arguments it runs.
fn plugin_actions() -> Vec<(String, String, Vec<String>)> {
    let text = std::fs::read_to_string(env::repo().join("herdr/herdr-plugin.toml")).unwrap_or_default();
    let mut out: Vec<(String, String, Vec<String>)> = Vec::new();
    let mut in_action = false;
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            in_action = t == "[[actions]]";
            if in_action {
                out.push((String::new(), String::new(), Vec::new()));
            }
            continue;
        }
        let Some(a) = out.last_mut().filter(|_| in_action) else { continue };
        if let Some(v) = toml_str(t, "id") {
            a.0 = v;
        } else if let Some(v) = toml_str(t, "title") {
            a.1 = v;
        } else if let Some(rest) = t.strip_prefix("command") {
            // command = ["../rs/target/release/corral", "layout", …]
            a.2 = rest.split('"').skip(1).step_by(2).skip(1).map(String::from).collect();
        }
    }
    out.retain(|a| !a.0.is_empty() && a.0 != "open-url");
    out
}

/// Where each of Corral's plugin actions goes in the palette, and its text there,
/// with its category first (English, Spanish), in display order. The manifest's own
/// titles ("Corral: …") are what herdr's palette shows. The language actions read
/// in the language they switch to.
const ACTIONS: &[(&str, Group, &str, &str)] = &[
    ("layout", Group::Layout, "Layout: agent first", "Layout: foco en el agente"),
    ("layout-code", Group::Layout, "Layout: code first", "Layout: foco en el código"),
    ("layout-notebook", Group::Layout, "Layout: notebook (script over the console, agent and variables on the right)", "Layout: notebook (script sobre la consola, agente y variables a la derecha)"),
    ("terminal-tab-on", Group::Layout, "Layout: open a terminal tab with it", "Layout: abrir una pestaña terminal junto a él"),
    ("terminal-tab-off", Group::Layout, "Layout: no terminal tab", "Layout: sin pestaña terminal"),
    ("layout-sizes", Group::Layout, "Layout: back to Corral's sizes (forgets the ones you left)", "Layout: volver a los tamaños de Corral (olvida los que dejaste)"),
    ("start-r", Group::Layout, "Layout: start with R", "Layout: partir con R"),
    ("start-python", Group::Layout, "Layout: start with Python", "Layout: partir con Python"),
    ("toggle", Group::Layout, "Layout: expand the script (or agent) or the console", "Layout: expandir el script (o el agente) o la consola"),
    ("script", Group::Layout, "Layout: add the script editor above the console", "Layout: agregar el editor de scripts sobre la consola"),
    ("close", Group::Layout, "Layout: close (the agent and the terminal tab too, when idle)", "Layout: cerrar (también el agente y la pestaña terminal, si están libres)"),
    ("quarto-preview", Group::Editor, "Quarto: preview the document in the editor, in the browser (updated each time you save)",
     "Quarto: vista previa del documento del editor, en el navegador (al día cada vez que guardas)"),
    ("quarto-stop", Group::Editor, "Quarto: stop the preview", "Quarto: detener la vista previa"),
    ("quarto-render", Group::Editor, "Quarto: render the document in the editor (the finished file, in its formats)",
     "Quarto: renderizar el documento del editor (el archivo terminado, en sus formatos)"),
    ("verify", Group::Editor, "Verify: rerun the script in the editor from scratch, in a copy of the project, and compare its files",
     "Verificar: volver a correr desde cero el script del editor, en una copia del proyecto, y comparar sus archivos"),
    ("review", Group::Editor, "Review: a second agent, with clean context, reviews the decisions in the script in the editor, as last verified",
     "Revisar: un segundo agente, con contexto limpio, revisa las decisiones del script del editor, tal como se verificó"),
    ("approvals", Group::Editor, "Approvals: what you approved to go out, and whether each still holds",
     "Aprobaciones: lo que aprobaste para salir, y si cada una sigue valiendo"),
    ("open-html", Group::Editor, "HTML: open the file in the editor in the browser (for a .qmd or .Rmd, its rendered HTML)",
     "HTML: abrir en el navegador el archivo del editor (de un .qmd o .Rmd, su HTML renderizado)"),
    ("lazygit", Group::Editor, "Git: lazygit, in the folder of the pane you are in", "Git: lazygit, en la carpeta del panel donde estás"),
    ("editor-buttons-on", Group::Editor, "Editor: buttons to run the code, in the status bar and on each chunk", "Editor: botones para ejecutar el código, en la barra de estado y en cada chunk"),
    ("editor-buttons-off", Group::Editor, "Editor: no buttons, the keys only", "Editor: sin botones, solo las teclas"),
    ("switch", Group::Console, "Console: R or Python", "Consola: R o Python"),
    ("r-version", Group::Console, "Console: R version (rig)", "Consola: versión de R (rig)"),
    ("python-version", Group::Console, "Console: Python version (uv)", "Consola: versión de Python (uv)"),
    ("checkpoints-on", Group::Console, "Console: keep the objects and plots if R or Python crashes", "Consola: conservar los objetos y gráficos si R o Python se cae"),
    ("checkpoints-off", Group::Console, "Console: don't keep checkpoints of the objects and plots", "Consola: no guardar respaldos de los objetos y gráficos"),
    ("send", Group::Console, "Console: send the selection (R or Python)", "Consola: enviar la selección (R o Python)"),
    ("send-sql", Group::Console, "Console: run the selection as SQL (DuckDB, in the session)", "Consola: ejecutar la selección como SQL (DuckDB, en la sesión)"),
    ("console", Group::Console, "Console: use this pane as the console", "Consola: usar este panel como consola"),
    ("vars", Group::Vars, "Variables: open them over the terminal", "Variables: abrirlas sobre la terminal"),
    ("plots", Group::Plots, "Plots: show them", "Gráficos: verlos"),
    ("mirador", Group::Plots, "Mirador: open it in the browser (plots and tables)", "Mirador: abrirlo en el navegador (gráficos y tablas)"),
    ("plot-size-window", Group::Plots, "Plots: Mirador fits them to its window", "Gráficos: Mirador los ajusta a su ventana"),
    ("plot-size-800", Group::Plots, "Plots: Mirador draws them at 800 × 500", "Gráficos: Mirador los dibuja de 800 × 500"),
    ("plot-size-1000", Group::Plots, "Plots: Mirador draws them at 1000 × 650", "Gráficos: Mirador los dibuja de 1000 × 650"),
    ("plot-size-1200", Group::Plots, "Plots: Mirador draws them at 1200 × 800", "Gráficos: Mirador los dibuja de 1200 × 800"),
    // Security: the profiles first (each one a mix of the two settings below them), the
    // console's project, then each setting on its own. The palette marks what is in effect.
    ("profile-open", Group::Security, "Open profile: run without asking, full results", "Perfil abierto: ejecutan sin preguntar, resultados completos"),
    ("profile-balanced", Group::Security, "Balanced profile: ask only for risky requests, full results", "Perfil equilibrado: preguntan solo por lo riesgoso, resultados completos"),
    ("profile-standard", Group::Security, "Standard profile: ask before each request, full results", "Perfil estándar: preguntan antes de cada petición, resultados completos"),
    ("profile-sensitive", Group::Security, "Sensitive profile: ask, results without values, no connections of its own", "Perfil sensible: preguntan, resultados sin valores, sin conexiones propias"),
    ("profile-project-sensitive", Group::Security, "Project: sensitive in every session", "Proyecto: sensible en cada sesión"),
    ("profile-project-clear", Group::Security, "Project: remove its profile", "Proyecto: quitar su perfil"),
    ("agents-ask", Group::Security, "Requests: ask before each one", "Peticiones: preguntar antes de cada una"),
    ("agents-balanced", Group::Security, "Requests: ask only for risky ones", "Peticiones: preguntar solo por las riesgosas"),
    ("agents-on", Group::Security, "Requests: run without asking", "Peticiones: ejecutar sin preguntar"),
    ("agents-off", Group::Security, "Requests: blocked, agents can't run code", "Peticiones: bloqueadas, los agentes no ejecutan código"),
    ("output-full", Group::Security, "Results: full", "Resultados: completos"),
    ("output-review", Group::Security, "Results: you review them first", "Resultados: los revisas tú primero"),
    ("output-structure", Group::Security, "Results: only the structure, without values", "Resultados: solo la estructura, sin valores"),
    ("audit-summary", Group::Security, "Audit: what the agents did in this session", "Auditoría: lo que hicieron los agentes en esta sesión"),
    ("audit-script", Group::Security, "Audit: save the code agents ran as a script", "Auditoría: guardar como script el código que corrieron los agentes"),
    ("audit-changes", Group::Security, "Audit: what agents changed in the data and files", "Auditoría: lo que los agentes cambiaron en los datos y archivos"),
    ("audit-noted", Group::Security, "Audit: what agents did without asking", "Auditoría: lo que los agentes hicieron sin preguntar"),
    ("audit-checks", Group::Security, "Audit: what agents checked", "Auditoría: lo que comprobaron los agentes"),
    ("profile-forget", Group::Security, "Requests: ask again for what this session allowed", "Peticiones: volver a preguntar por lo que esta sesión permitió"),
    ("approval-notice-on", Group::Security, "Approvals: a notice when one waits (on your desktop too)", "Aprobaciones: un aviso cuando una espera (también en tu escritorio)"),
    ("approval-notice-off", Group::Security, "Approvals: no notice, only the popup", "Aprobaciones: sin aviso, solo la ventana"),
    ("approval-review-on", Group::Security, "Approvals: a second agent reviews a script before an agent asks you to approve it",
     "Aprobaciones: un segundo agente revisa un script antes de que un agente te pida aprobarlo"),
    ("approval-review-off", Group::Security, "Approvals: no review before an agent asks, only when you ask for one",
     "Aprobaciones: sin revisión antes de que un agente pida, solo cuando tú la pides"),
    ("turn-review-on", Group::Security, "Agents' turns: a second agent reviews one before the agent answers, when it did more than look at the data",
     "Turnos de los agentes: un segundo agente revisa uno antes de que el agente responda, cuando hizo más que mirar los datos"),
    ("turn-review-off", Group::Security, "Agents' turns: no review at their end", "Turnos de los agentes: sin revisión al terminar"),
    ("reviewer-claude", Group::Security, "Review: by Claude Code, its default model (Anthropic's)", "Revisión: la hace Claude Code, con su modelo por defecto (de Anthropic)"),
    ("reviewer-claude-opus", Group::Security, "Review: by Claude Code, with Opus", "Revisión: la hace Claude Code, con Opus"),
    ("reviewer-claude-sonnet", Group::Security, "Review: by Claude Code, with Sonnet", "Revisión: la hace Claude Code, con Sonnet"),
    ("reviewer-claude-fable", Group::Security, "Review: by Claude Code, with Fable", "Revisión: la hace Claude Code, con Fable"),
    ("reviewer-agy", Group::Security, "Review: by Antigravity, Gemini 4 Neon High, its default (Google's model)",
     "Revisión: la hace Antigravity, Gemini 4 Neon High, su modelo por defecto (de Google)"),
    ("reviewer-agy-gemini-4-neon-xhigh", Group::Security, "Review: by Antigravity, with Gemini 4 Neon XHigh (slower)", "Revisión: la hace Antigravity, con Gemini 4 Neon XHigh (más lenta)"),
    ("reviewer-agy-gemini-4-neon-medium", Group::Security, "Review: by Antigravity, with Gemini 4 Neon Medium (faster)", "Revisión: la hace Antigravity, con Gemini 4 Neon Medium (más rápida)"),
    ("reviewer-agy-gemini-4-neon-low", Group::Security, "Review: by Antigravity, with Gemini 4 Neon Low (fastest)", "Revisión: la hace Antigravity, con Gemini 4 Neon Low (la más rápida)"),
    ("audit-30", Group::Security, "Audit: keep the log 30 days", "Auditoría: guardar el registro 30 días"),
    ("audit-90", Group::Security, "Audit: keep the log 90 days (the default)", "Auditoría: guardar el registro 90 días (lo predeterminado)"),
    ("audit-365", Group::Security, "Audit: keep the log a year", "Auditoría: guardar el registro un año"),
    ("audit-forward-system", Group::Security, "Audit: copy each new line to the system log, where programs running as you can't change it",
     "Auditoría: copiar cada línea nueva al registro del sistema, donde los programas que corren como tú no pueden cambiarla"),
    ("audit-forward-off", Group::Security, "Audit: no copy, only the log on this machine", "Auditoría: sin copia, solo el registro de esta máquina"),
    ("audit-forward-line", Group::Security, "Audit: copies get each whole line, the agents' code included",
     "Auditoría: las copias reciben cada línea completa, con el código de los agentes"),
    ("audit-forward-digest", Group::Security, "Audit: copies get only each line's fingerprint (SHA-256), none of its code",
     "Auditoría: las copias reciben solo la huella de cada línea (SHA-256), nada de su código"),
    ("context", Group::Security, "What your agent sees (consoles, SQL, its rules)", "Lo que ve tu agente (consolas, SQL, sus reglas)"),
    ("agent-claude", Group::Agent, "Agent: Claude Code in its pane", "Agente: Claude Code en su panel"),
    ("agent-codex", Group::Agent, "Agent: Codex in its pane", "Agente: Codex en su panel"),
    ("agent-gemini", Group::Agent, "Agent: Gemini CLI in its pane", "Agente: Gemini CLI en su panel"),
    ("agent-opencode", Group::Agent, "Agent: opencode in its pane", "Agente: opencode en su panel"),
    ("agent-none", Group::Agent, "Agent: none, a shell in its pane", "Agente: ninguno, una shell en su panel"),
    ("hint-on", Group::Agent, "Agent: told at its start that Corral's consoles are there", "Agente: avisado al arrancar de que las consolas de Corral están ahí"),
    ("hint-off", Group::Agent, "Agent: not told at its start, only its skill", "Agente: sin aviso al arrancar, solo su skill"),
    ("theme-dark-2026", Group::Settings, "Theme: Dark 2026 (VS Code's and Positron's)", "Tema: Dark 2026 (el de VS Code y Positron)"),
    ("theme-herdr", Group::Settings, "Theme: back to herdr's", "Tema: volver al de herdr"),
    ("language-en", Group::Settings, "Language: English", "Language: English"),
    ("language-es", Group::Settings, "Idioma: español", "Idioma: español"),
    ("update", Group::Settings, "Update: install the latest version of Corral", "Actualizar: instalar la última versión de Corral"),
    ("update-previous", Group::Settings, "Update: back to the previous version", "Actualizar: volver a la versión anterior"),
    ("update-look", Group::Settings, "Update: look for a newer version, without installing", "Actualizar: buscar una versión nueva, sin instalar"),
    ("update-check-on", Group::Settings, "Update: tell me when there is a new version", "Actualizar: avisarme cuando haya una versión nueva"),
    ("update-check-off", Group::Settings, "Update: don't check for new versions", "Actualizar: no revisar si hay versiones nuevas"),
    ("telemetry-on", Group::Settings, "Anonymous count: count my installs and weekly use", "Conteo anónimo: contar mis instalaciones y el uso semanal"),
    ("telemetry-off", Group::Settings, "Anonymous count: send nothing", "Conteo anónimo: no enviar nada"),
    ("keys", Group::Help, "Help: shortcuts and actions (this palette)", "Ayuda: atajos y acciones (esta paleta)"),
    ("news", Group::Help, "Help: what's new in this version of Corral", "Ayuda: novedades de esta versión de Corral"),
];

/// A plugin action's place and text in the palette, in the user's language; an
/// action this list doesn't know yet goes under Layouts with its own title.
fn action_label(id: &str, title: &str) -> (Group, String, usize) {
    match ACTIONS.iter().position(|a| a.0 == id) {
        // With a newer Corral out, the entry names it.
        Some(i) if id == "update" && crate::install::newer_version().is_some() => {
            let v = crate::install::newer_version().unwrap_or_default();
            (ACTIONS[i].1, trf!("Update: Corral {v} is out, install it", "Actualizar: salió Corral {v}, instalarla"), i)
        }
        // A month without looking: the entry says how long.
        Some(i) if id == "update-look" && crate::install::check_reminder().is_some() => {
            let d = crate::install::check_reminder().unwrap_or_default();
            (ACTIONS[i].1, trf!("Update: look for a newer version ({d} days since the last look)",
                                "Actualizar: buscar una versión nueva (hace {d} días que no se busca)"), i)
        }
        Some(i) => (ACTIONS[i].1, tr(ACTIONS[i].2, ACTIONS[i].3).to_string(), i),
        None => (Group::Layout, tidy(title), ACTIONS.len()),
    }
}

/// A plugin action's text as the palette shows it ("Quarto: render the document in the
/// editor…"), for the popup that says why it failed. None for one the palette doesn't list.
pub fn action_text(id: &str) -> Option<String> {
    let title = plugin_actions().into_iter().find(|a| a.0 == id)?.1;
    Some(action_label(id, &title).1)
}

fn tidy(title: &str) -> String {
    let t = title.strip_prefix("Corral: ").unwrap_or(title);
    let mut c = t.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

fn herdr_key(prefix: &str, key: &str) -> String {
    match key.strip_prefix("prefix+") {
        Some(rest) => format!("{prefix} {}", rest.replace("minus", "-")),
        None => key.to_string(),
    }
}

fn fresh_key(kb: &Value) -> String {
    let mods: Vec<&str> = kb.get("modifiers").arr().iter().filter_map(|m| m.str()).collect();
    let key = kb.get("key").str().unwrap_or("");
    let key = match key {
        "7" if mods == ["ctrl"] => "/".to_string(), // terminals send Ctrl+/ as Ctrl+7
        "minus" => "-".to_string(),
        k if k.len() > 1 && !k.starts_with('F') => k.to_lowercase(),
        k => k.to_string(),
    };
    let mut parts: Vec<String> = mods.iter().map(|m| m.to_string()).collect();
    parts.push(key);
    parts.join("+")
}

/// An editor action as the palette lists it: with the button that does the same, while
/// the editor shows its buttons (`corral config editor_buttons`), so a search for the
/// button's name finds its key too.
fn palette_editor_desc(action: &str, buttons: bool) -> String {
    if !buttons {
        return editor_desc(action);
    }
    match action {
        "corral_run_line" => tr("Run the line or the selection (or ▷, in the status bar)", "Ejecutar la línea o la selección (o ▷, en la barra de estado)"),
        "corral_run_file" => tr("Run the whole file; in a document, every chunk (or ▷▷)", "Ejecutar el archivo completo; en un documento, todos los chunks (o ▷▷)"),
        "corral_run_chunk" => tr("Run the chunk (Quarto, R Markdown; or ▷ Run Cell)", "Ejecutar el chunk (Quarto, R Markdown; o ▷ Ejecutar chunk)"),
        "corral_run_above" => tr("Run the chunks above (Quarto, R Markdown; or Run Above)", "Ejecutar los chunks de arriba (Quarto, R Markdown; o Ejecutar arriba)"),
        _ => return editor_desc(action),
    }.to_string()
}

fn editor_desc(action: &str) -> String {
    match action {
        "corral_save" => tr("Save (a draft asks where)", "Guardar (el borrador pregunta dónde)"),
        "corral_run_line" => tr("Run the line or the selection", "Ejecutar la línea o la selección"),
        "corral_run_file" => tr("Run the whole file (in a Quarto or R Markdown document, every chunk)", "Ejecutar el archivo completo (en un documento Quarto o R Markdown, todos los chunks)"),
        "corral_run_chunk" => tr("Run the chunk (Quarto, R Markdown)", "Ejecutar el chunk (Quarto, R Markdown)"),
        "corral_run_above" => tr("Run the chunks above (Quarto, R Markdown)", "Ejecutar los chunks de arriba (Quarto, R Markdown)"),
        "corral_insert_assign" => tr("Insert <-", "Insertar <-"),
        "corral_insert_pipe" => tr("Insert |>", "Insertar |>"),
        "toggle_comment" => tr("Comment or uncomment", "Comentar o descomentar"),
        "lsp_completion" => tr("Autocomplete", "Autocompletar"),
        other => other,
    }
    .to_string()
}

/// "Run the line" under the category "Editor": "Editor: run the line".
fn categorized(category: &str, desc: &str) -> String {
    let mut c = desc.chars();
    let first = c.next().map(|f| f.to_lowercase().collect::<String>()).unwrap_or_default();
    format!("{category}: {first}{}", c.as_str())
}

/// Keys that come from the code: (English, Spanish, keys), under a category (English, Spanish).
/// Where a key the palette only describes works, by its entry's id: those of a pane or a
/// window (the variables pane, the table viewer, Mirador, the editor, the console). None for
/// the rest.
fn works_in(id: &str) -> Option<&'static str> {
    Some(match id.split(':').next().unwrap_or("") {
        "vars" => tr("in the variables pane", "en el panel de variables"),
        "table" => tr("in the table viewer (View)", "en el visor de tablas (View)"),
        "mirador" | "mirador-table" => tr("in Mirador, in the browser", "en Mirador, en el navegador"),
        "editor" | "editor-fixed" => tr("in the script editor", "en el editor de scripts"),
        "console" => tr("in the console", "en la consola"),
        _ => return None,
    })
}

/// What Enter does with an entry that has no action of its own: press its key in the pane
/// it works in (the script editor, Corral's R console, the variables pane), or open the
/// window where it works when Corral can't press keys there (Mirador; the variables, from
/// which a table opens in the viewer). None for herdr's own keys and an entry that only
/// says what is in effect.
#[derive(Debug, PartialEq)]
enum OnEnter {
    Press { label: &'static str, key: String },
    Open(&'static str),
}

fn on_enter(e: &Entry) -> Option<OnEnter> {
    let key = || e.keys.first().and_then(|k| herdr_name(k));
    match e.id.split(':').next().unwrap_or("") {
        "editor" | "editor-fixed" => Some(OnEnter::Press { label: "corral:script", key: key()? }),
        "console" => Some(OnEnter::Press { label: "corral:r", key: key()? }),
        "vars" => Some(OnEnter::Press { label: "corral:vars", key: key()? }),
        "mirador" | "mirador-table" => Some(OnEnter::Open("mirador")),
        "table" => Some(OnEnter::Open("vars")),
        _ => None,
    }
}

/// A key as the palette shows it, named as herdr's send-keys takes it: ↑ is up, F5 is f5,
/// the editor's backtab is shift+tab, and a range (1–5) its first key. A letter keeps its
/// case (G is shift+g). None for the keys send-keys doesn't take (page up and down, home,
/// end, delete, insert): the palette then says where the key works.
fn herdr_name(key: &str) -> Option<String> {
    let key = key.split('–').next().unwrap_or(key);
    let named = match key {
        "↑" => "up",
        "↓" => "down",
        "←" => "left",
        "→" => "right",
        k => k,
    };
    let (mods, last) = named.rsplit_once('+').filter(|(mods, _)| !mods.is_empty()).unwrap_or(("", named));
    if matches!(last, "pgup" | "pgdn" | "pageup" | "pagedown" | "home" | "end" | "delete" | "insert") {
        return None;
    }
    let mut mods = mods.to_lowercase();
    let last = match last {
        "backtab" => {
            if !mods.split('+').any(|m| m == "shift") {
                mods = if mods.is_empty() { "shift".into() } else { format!("{mods}+shift") };
            }
            "tab".to_string()
        }
        f if f.len() > 1 && f.starts_with('F') && f[1..].chars().all(|c| c.is_ascii_digit()) => f.to_lowercase(),
        k => k.to_string(),
    };
    Some(if mods.is_empty() { last } else { format!("{mods}+{last}") })
}

/// The pane with `label` in this workspace, by its id.
fn pane_here(label: &str) -> Option<String> {
    let ws = env::current_workspace()?;
    let panes = crate::herdr::panes(Some(&ws)).ok()?;
    crate::herdr::labeled(&panes, label).map(|p| crate::herdr::pane_id(p).to_string())
}

/// What the palette does once it closes: run an action, or press a key in a pane.
enum Chosen {
    Run((String, Vec<String>)),
    Press(String, String),
}

/// Press `key` in `pane` once the popup has closed, with the focus there so you see it:
/// `corral _press PANE KEY`, on its own like run_action.
fn press_later(pane: &str, key: &str) {
    let mut cmd = Command::new(std::env::current_exe().unwrap_or_else(|_| "corral".into()));
    cmd.args(["_press", pane, key])
        .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    // SAFETY: setsid() is async-signal-safe and touches nothing of the parent.
    unsafe {
        cmd.pre_exec(|| {
            setsid();
            Ok(())
        });
    }
    let _ = cmd.spawn();
}

/// `corral _press PANE KEY`: after the palette's popup has closed, focus the pane and
/// press the key there, as herdr's send-keys names it.
pub fn press(args: &[String]) -> Result<(), String> {
    let [pane, key] = args else { return Err("usage: corral _press PANE KEY".into()) };
    std::thread::sleep(std::time::Duration::from_millis(250));
    let mut last = String::new();
    for _ in 0..6 {
        let _ = crate::herdr::focus(pane);
        match crate::herdr::cli(&["pane", "send-keys", pane, key]) {
            Ok(_) => return Ok(()),
            Err(e) => last = e,
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    Err(last)
}

fn fixed(group: Group, prefix: &str, category: (&str, &str), items: &[(&str, &str, &[&str])]) -> Vec<Entry> {
    items.iter().enumerate().map(|(i, (en, es_text, keys))| Entry {
        group,
        keys: keys.iter().map(|k| k.to_string()).collect(),
        desc: categorized(tr(category.0, category.1), tr(en, es_text)),
        id: format!("{prefix}:{}", i + 1),
        run: None,
        current: "",
    }).collect()
}

/// Mark what is in effect among the Security and Agent entries. The console in view
/// can run by stricter rules than the global settings (its project's profile, its own
/// sensitive mark): then what it runs by is "● active" and the global value "● global";
/// when they agree, the profile is "● active" and each setting "●". A mix that is no
/// profile shows as an entry of its own. The project entries name the console's folder,
/// and go without a console here: their action would have no folder to act on.
fn mark_in_effect(list: &mut Vec<Entry>) {
    // The agent the layout opens: CORRAL_AGENT (empty for a shell), the setting, else
    // the first one installed.
    let chosen = std::env::var("CORRAL_AGENT").ok().or_else(|| env::config().get("agent").str().map(String::from));
    let agent = match chosen {
        Some(a) if a.trim().is_empty() || a == "none" => "none".to_string(),
        Some(a) => a.split_whitespace().next().unwrap_or("").to_string(),
        None => env::first_agent(|cmd| env::which(cmd).is_some()).unwrap_or("none").to_string(),
    };
    let notice = env::config().get("approval_notice").str() != Some("off");
    let allows = crate::profile::console_here()
        .map(|s| crate::profile::session_allows(std::path::Path::new(s.get("dir").str().unwrap_or(""))))
        .unwrap_or_default();
    let previous = crate::install::previous_version();
    mark(list, &crate::profile::in_effect(), crate::audit::keep_days(), &agent, notice, &allows, previous.as_deref());
    mark_buttons(list, env::config().get("editor_buttons").str() != Some("off"));
    mark_hint(list, env::config().get("agent_hint").str() != Some("off"));
    mark_review(list, crate::review::before_approvals());
    mark_turn_review(list, crate::turn::on());
    mark_reviewer(list, &crate::review::Reviewer::chosen(), |p| env::which(p).is_some());
    let cfg = env::config();
    mark_forward(list, cfg.get("audit_forward").str(), crate::audit::forward_digest(&cfg));
}

/// Where each new line of the audit log is copied (`corral config audit_forward`: the
/// system log, off, or a command of yours, which neither entry marks) and what the copy gets.
fn mark_forward(list: &mut [Entry], forward: Option<&str>, digest: bool) {
    let to = match forward.map(str::trim) {
        None | Some("" | "off") => "off",
        Some(v) => v,
    };
    for e in list.iter_mut() {
        if let Some(v) = e.id.strip_prefix("herdr:audit-forward-") {
            let on = match v {
                "line" => !digest,
                "digest" => digest,
                _ => v == to,
            };
            e.current = if on { "●" } else { "" };
        }
    }
}

/// Whether a second agent reviews a script before an agent's request to approve it
/// reaches you (`corral config approval_review`, on by default).
fn mark_review(list: &mut [Entry], on: bool) {
    for e in list.iter_mut() {
        if let Some(v) = e.id.strip_prefix("herdr:approval-review-") {
            e.current = if (v == "on") == on { "●" } else { "" };
        }
    }
}

/// Who reviews and with which model (`corral config review_agent`, `review_model`): the one
/// in effect is marked, auto's choice too. A reviewer's other models are offered only when
/// it is installed; its entry with its default model, always.
fn mark_reviewer(list: &mut Vec<Entry>, now: &crate::review::Reviewer, installed: impl Fn(&str) -> bool) {
    use crate::review::Tool;
    // In effect as an entry names it: reviewer-claude, reviewer-claude-opus, reviewer-agy, …
    let effect = match (&now.tool, now.model.as_deref()) {
        (Tool::Claude, None) => Some("reviewer-claude".to_string()),
        (Tool::Agy, Some(crate::review::AGY_MODEL)) => Some("reviewer-agy".to_string()),
        (Tool::Claude | Tool::Agy, Some(m)) => Some(format!("reviewer-{}-{m}", now.name())),
        _ => None,
    };
    list.retain_mut(|e| {
        let Some(id) = e.id.strip_prefix("herdr:reviewer-") else { return true };
        e.current = if effect.as_deref().and_then(|x| x.strip_prefix("reviewer-")) == Some(id) { "●" } else { "" };
        match id.split_once('-') {
            Some((tool, _)) => installed(tool) || !e.current.is_empty(),
            None => true,
        }
    });
}

/// Whether an agent's turn is reviewed at its end (`corral config turn_review`, on by default).
fn mark_turn_review(list: &mut [Entry], on: bool) {
    for e in list.iter_mut() {
        if let Some(v) = e.id.strip_prefix("herdr:turn-review-") {
            e.current = if (v == "on") == on { "●" } else { "" };
        }
    }
}

/// Whether agents hear at their start that Corral is open (`corral config agent_hint`, on by default).
fn mark_hint(list: &mut [Entry], on: bool) {
    for e in list.iter_mut() {
        if let Some(v) = e.id.strip_prefix("herdr:hint-") {
            e.current = if (v == "on") == on { "●" } else { "" };
        }
    }
}

/// Whether the script editor shows its buttons (`corral config editor_buttons`, on by default).
fn mark_buttons(list: &mut [Entry], on: bool) {
    for e in list.iter_mut() {
        if let Some(v) = e.id.strip_prefix("herdr:editor-buttons-") {
            e.current = if (v == "on") == on { "●" } else { "" };
        }
    }
}

/// mark_in_effect, given what is in effect: the profile and project, the audit log's
/// days (None: forever) and the agent's command.
/// `notice`: whether a waiting approval gets a notice; `allows`: what the console in view
/// allowed for the rest of its session; `previous`: the version an update replaced.
fn mark(list: &mut Vec<Entry>, now: &crate::profile::InEffect, audit: Option<i64>, agent: &str, notice: bool, allows: &[String],
        previous: Option<&str>) {
    let (global, console) = (now.global, now.console);
    let same = global == console;
    let active = tr("● active", "● activo");
    let global_mark = tr("● global", "● global");
    // The mark for an entry whose value is `v` among the global one and the console's.
    let pick = |v: &str, g: &str, c: &str, agree: &'static str| -> &'static str {
        match (v == g, v == c) {
            (true, true) => agree,
            (false, true) => active,
            (true, false) => global_mark,
            _ => "",
        }
    };
    let custom = |mix: crate::profile::Mix, current: &'static str| Entry {
        group: Group::Security, keys: Vec::new(),
        desc: trf!("Profile: custom ({})", "Perfil: a medida ({})", crate::profile::mix_in_words(mix.access, mix.output)),
        id: "profile-custom".into(), run: None, current,
    };
    let mut keep = Vec::with_capacity(list.len() + 2);
    for mut e in list.drain(..) {
        let Some(id) = e.id.strip_prefix("herdr:").map(String::from) else {
            keep.push(e);
            continue;
        };
        if id == "profile-open" {
            if global.profile == "custom" {
                keep.push(custom(global, if same { active } else { global_mark }));
            }
            if console.profile == "custom" && !same {
                keep.push(custom(console, active));
            }
        }
        match id.as_str() {
            "profile-open" | "profile-balanced" | "profile-standard" | "profile-sensitive" => {
                let name = &id["profile-".len()..];
                e.current = pick(name, global.profile, console.profile, active);
            }
            "profile-project-sensitive" | "profile-project-clear" => {
                let Some(project) = &now.project else { continue };
                // The folder's name: a whole path would push the rest out of a narrow palette.
                // Shown with its control characters written out, so a folder's name can't
                // move the cursor or clear the screen when the palette draws it.
                let dir = &project.dir;
                let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| crate::profile::short(dir));
                let folder = crate::term::visible(&name, false).0;
                if id.ends_with("sensitive") {
                    e.desc = trf!("Project {folder}: sensitive in every session", "Proyecto {folder}: sensible en cada sesión");
                    if project.applies.as_deref() == Some("sensitive") {
                        e.current = "●";
                    }
                } else {
                    // Only a profile set for this very folder can be removed from here; what
                    // then applies there is the global profile, or a folder's above it.
                    if project.own.is_none() {
                        continue;
                    }
                    let rest = project.without_own;
                    e.desc = match rest.profile {
                        "custom" => trf!("Project {folder}: remove its profile (then: {})", "Proyecto {folder}: quitar su perfil (queda: {})",
                                         crate::profile::mix_in_words(rest.access, rest.output)),
                        p => trf!("Project {folder}: remove its profile (back to {})", "Proyecto {folder}: quitar su perfil (vuelve al {})", crate::profile::shown(p)),
                    };
                }
            }
            // Only with something to forget: what the console in view allowed for its session.
            "profile-forget" => {
                if allows.is_empty() {
                    continue;
                }
                let what = crate::profile::allows_words(allows);
                e.desc = trf!("Requests: ask again before {what} (allowed for this session)",
                              "Peticiones: volver a preguntar antes de {what} (permitido en esta sesión)");
            }
            // Only after an update: the version it replaced, by name.
            "update-previous" => {
                let Some(v) = previous else { continue };
                e.desc = trf!("Update: back to Corral {v}, the version you had before", "Actualizar: volver a Corral {v}, la versión que tenías antes");
            }
            "approval-notice-on" | "approval-notice-off" => {
                e.current = if notice == id.ends_with("on") { "●" } else { "" };
            }
            _ => {
                e.current = if let Some(a) = id.strip_prefix("agents-") {
                    pick(a, global.access, console.access, "●")
                } else if let Some(o) = id.strip_prefix("output-") {
                    pick(o, global.output, console.output, "●")
                } else if id.strip_prefix("audit-").and_then(|d| d.parse::<i64>().ok()).is_some_and(|d| Some(d) == audit)
                    || id.strip_prefix("agent-") == Some(agent) {
                    "●"
                } else {
                    ""
                };
            }
        }
        keep.push(e);
    }
    *list = keep;
}

/// Every shortcut, in display order.
pub fn entries() -> Vec<Entry> {
    let (prefix, binds) = herdr_bindings(&std::fs::read_to_string(herdr_config_path()).unwrap_or_default());
    let mut list = Vec::new();

    // lazygit only when you installed it: Corral doesn't bring it.
    let lazygit = crate::lazygit::installed();
    let mut actions: Vec<(usize, Entry)> = plugin_actions().into_iter().filter(|a| a.0 != "lazygit" || lazygit).map(|(id, title, args)| {
        let command = format!("corral.{id}");
        let keys = binds.iter()
            .filter(|b| b.kind == "plugin_action" && b.command == command || id == "lazygit" && b.kind != "plugin_action" && runs(&b.command, "lazygit"))
            .map(|b| herdr_key(&prefix, &b.key)).collect();
        let (group, desc, order) = action_label(&id, &title);
        (order, Entry { group, keys, desc, id: format!("herdr:{id}"), run: Some((id, args)), current: "" })
    }).collect();
    actions.sort_by_key(|(order, _)| *order);
    list.extend(actions.into_iter().map(|(_, e)| e));
    list.push(Entry { group: Group::Help, keys: vec![format!("{prefix} ?")],
                      desc: tr("Help: all of herdr's shortcuts (panes, tabs, workspaces)", "Ayuda: todos los atajos de herdr (paneles, pestañas, espacios)").into(),
                      id: "herdr:help".into(), run: None, current: "" });

    let fresh = env::read_json(&fresh_config_path());
    let mut editor_actions: Vec<(String, Vec<String>)> = Vec::new();
    for kb in fresh.get("keybindings").arr() {
        let Some(action) = kb.get("action").str() else { continue };
        match editor_actions.iter_mut().find(|(a, _)| a == action) {
            Some((_, keys)) => keys.push(fresh_key(kb)),
            None => editor_actions.push((action.to_string(), vec![fresh_key(kb)])),
        }
    }
    let buttons = env::config().get("editor_buttons").str() != Some("off");
    for (action, keys) in editor_actions {
        let desc = palette_editor_desc(&action, buttons);
        list.push(Entry { group: Group::Editor, keys, desc: categorized("Editor", &desc), id: format!("editor:{action}"), run: None, current: "" });
    }
    list.extend(fixed(Group::Editor, "editor-fixed", ("Editor", "Editor"), &[
        ("Command palette (all its actions)", "Paleta de comandos (todas sus acciones)", &["ctrl+p"]),
        ("Find in the file", "Buscar en el archivo", &["ctrl+f"]),
        ("Undo", "Deshacer", &["ctrl+z"]),
        ("Close (the drafts are discarded)", "Cerrar (los borradores se descartan)", &["ctrl+q"]),
        // The keys work where the focus is: a file previewed from the explorer leaves it there.
        ("Switch between the file explorer and the code (the run keys work only in the code)",
         "Cambiar entre el explorador de archivos y el código (las teclas para ejecutar funcionan solo en el código)", &["ctrl+e"]),
        ("From the file explorer back to the code (a previewed file leaves the focus in the explorer)",
         "Del explorador de archivos de vuelta al código (un archivo en vista previa deja el foco en el explorador)", &["esc"]),
    ]));
    // The line editor of Corral's R console (Ark); IPython has its own.
    list.extend(fixed(Group::Console, "console", ("R console", "Consola de R"), &[
        ("Run, if the expression is complete", "Ejecutar, si la expresión está completa", &["enter"]),
        ("Run even if something is left open", "Ejecutar aunque falte cerrar algo", &["ctrl+j", "alt+enter"]),
        ("History (with something typed, only what starts the same)", "Historial (con algo escrito, solo lo que empieza igual)", &["↑", "↓"]),
        ("Complete names, arguments and columns", "Completar nombres, argumentos y columnas", &["tab"]),
        ("Interrupt what is running, or clear what you typed", "Interrumpir lo que corre, o borrar lo escrito", &["ctrl+c"]),
        ("Close (on an empty line)", "Cerrar (en una línea vacía)", &["ctrl+d"]),
        ("Clear the screen", "Limpiar la pantalla", &["ctrl+l"]),
        ("Go to the start or the end of the line", "Ir al inicio o al final de la línea", &["ctrl+a", "ctrl+e"]),
        ("Delete to the end, to the start or the previous word", "Borrar hasta el final, hasta el inicio o la palabra anterior", &["ctrl+k", "ctrl+u", "ctrl+w"]),
    ]));
    list.extend(fixed(Group::Vars, "vars", ("Variables", "Variables"), &[
        ("Switch tabs (data, plots, values, functions, other)", "Cambiar de pestaña (datos, gráficos, valores, funciones, otros)", &["←", "→", "1–5"]),
        ("Move", "Moverse", &["↑", "↓", "pgup", "pgdn"]),
        ("Open the selected one (a table in the viewer, a plot in Mirador, a value with str())", "Abrir el seleccionado (una tabla en el visor, un gráfico en Mirador, un valor con str())", &["enter"]),
        ("Open the table in Mirador, in the browser (ctrl+o while searching)", "Abrir la tabla en Mirador, en el navegador (ctrl+o mientras buscas)", &["m", "ctrl+o"]),
        ("Search (the arrows pick among the results)", "Buscar (las flechas eligen entre los resultados)", &["/"]),
        ("Close the window", "Cerrar la ventana", &["q"]),
    ]));
    list.extend(fixed(Group::Table, "table", ("Table", "Tabla"), &[
        ("Move through the rows", "Moverse por las filas", &["↑", "↓", "pgup", "pgdn", "g", "G"]),
        ("Move through the columns (also the sideways wheel)", "Moverse por las columnas (también la rueda lateral)", &["←", "→", "0", "$"]),
        ("Sort by the column", "Ordenar por la columna", &["s"]),
        ("Search for a text in every column", "Buscar un texto en todas las columnas", &["/"]),
        ("Filter with a condition, in R or in SQL", "Filtrar con una condición, en R o en SQL", &["f"]),
        ("Keep only the rows with the cell's value", "Dejar solo las filas con el valor de la celda", &["="]),
        ("Clear the filters and the search", "Quitar los filtros y la búsqueda", &["x"]),
        ("Show the whole row", "Ver la fila completa", &["enter"]),
        ("Summary of each column", "Resumen de cada columna", &["i"]),
        ("Open it in Mirador, in the browser", "Abrirla en Mirador, en el navegador", &["m"]),
        ("Close", "Cerrar", &["q"]),
    ]));
    list.extend(fixed(Group::Plots, "mirador", ("Mirador", "Mirador"), &[
        ("Previous or next plot", "Gráfico anterior o siguiente", &["←", "→"]),
        ("Copy the plot as a PNG image", "Copiar el gráfico como imagen PNG", &["c"]),
        ("Show these shortcuts", "Ver estos atajos", &["?"]),
    ]));
    // A table tab in Mirador has the table viewer's keys.
    list.extend(fixed(Group::Plots, "mirador-table", ("Mirador table", "Tabla en Mirador"), &[
        ("Move through the rows", "Moverse por las filas", &["↑", "↓", "pgup", "pgdn", "g", "G"]),
        ("Move through the columns", "Moverse por las columnas", &["←", "→", "0", "$"]),
        ("Sort by the column", "Ordenar por la columna", &["s"]),
        ("Search for a text in every column", "Buscar un texto en todas las columnas", &["/"]),
        ("Filter with a condition, in R or in SQL", "Filtrar con una condición, en R o en SQL", &["f"]),
        ("Keep only the rows with the cell's value", "Dejar solo las filas con el valor de la celda", &["="]),
        ("Clear the filters and the search", "Quitar los filtros y la búsqueda", &["x"]),
        ("Show the whole row", "Ver la fila completa", &["enter"]),
        ("Summary of each column", "Resumen de cada columna", &["i"]),
    ]));
    mark_in_effect(&mut list);
    // In display order: by group, and within one as listed here.
    list.sort_by(|a, b| a.group.partial_cmp(&b.group).unwrap_or(std::cmp::Ordering::Equal));
    list
}

// --------------------------------------------------------------------------- search

fn norm(s: &str) -> String {
    s.to_lowercase().chars().map(|c| match c {
        'á' | 'à' | 'ä' => 'a',
        'é' | 'è' | 'ë' => 'e',
        'í' | 'ì' | 'ï' => 'i',
        'ó' | 'ò' | 'ö' => 'o',
        'ú' | 'ù' | 'ü' => 'u',
        'ñ' => 'n',
        c => c,
    }).collect()
}

/// Every word of the query appears in the description, the keys or the group.
fn matches(e: &Entry, words: &[String]) -> bool {
    let hay = norm(&format!("{} {} {} {}", e.desc, e.keys.join(" "), e.group.name(), e.id));
    words.iter().all(|w| hay.contains(w.as_str()))
}

fn filter<'a>(all: &'a [Entry], q: &str) -> Vec<&'a Entry> {
    let words: Vec<String> = norm(q).split_whitespace().map(String::from).collect();
    all.iter().filter(|e| matches(e, &words)).collect()
}

// --------------------------------------------------------------------------- palette

enum Row {
    Header(Group),
    Item(usize),
    Gap,
}

fn rows_for(shown: &[&Entry]) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut group = None;
    for (i, e) in shown.iter().enumerate() {
        if group != Some(e.group) {
            if !rows.is_empty() {
                rows.push(Row::Gap);
            }
            rows.push(Row::Header(e.group));
            group = Some(e.group);
        }
        rows.push(Row::Item(i));
    }
    rows
}

/// A shortcut you can change: one of Corral's herdr actions or editor actions.
fn changeable(id: &str) -> bool {
    id.starts_with("herdr:") && id != "herdr:help" || id.starts_with("editor:")
}

/// `footer`: lines for the bottom of the palette (a message, or changing a key)
/// instead of the usual hint.
#[allow(clippy::too_many_arguments)]
fn draw(c: &Colors, cols: usize, height: usize, q: &str, shown: &[&Entry], total: usize, sel: usize, top: &mut usize, footer: &[String]) {
    let mut f = String::from("\x1b[H\x1b[2J");
    let count = if q.is_empty() { trf!("{total} shortcuts", "{total} atajos") } else { trf!("{} of {total}", "{} de {total}", shown.len()) };
    let search = if q.is_empty() {
        format!("{}{}{RESET}", c.dim, tr("Search for a shortcut or an action…", "Busca un atajo o una acción…"))
    } else {
        format!("{}{q}{RESET}{}▏{RESET}", c.text, c.accent)
    };
    f += &format!("\x1b[1;2H{}⌕{RESET}  {search}\x1b[1;{}H{}{count}{RESET}", c.accent, cols.saturating_sub(width(&count)), c.dim);
    f += &format!("\x1b[2;1H{}{}{RESET}", c.dim, "─".repeat(cols));

    let rows = rows_for(shown);
    let list_h = height.saturating_sub(4 + footer.len().saturating_sub(1));
    let sel_row = rows.iter().position(|r| matches!(r, Row::Item(i) if *i == sel)).unwrap_or(0);
    // Keep the selection in view, with its group's title when it is the first item.
    let want_top = if sel_row > 0 && matches!(rows[sel_row - 1], Row::Header(_)) { sel_row - 1 } else { sel_row };
    if want_top < *top {
        *top = want_top;
    } else if sel_row >= *top + list_h {
        *top = sel_row + 1 - list_h;
    }
    if shown.is_empty() {
        f += &format!("\x1b[4;4H{}{}{RESET}", c.muted, trf!("Nothing matches “{q}”", "Nada coincide con «{q}»"));
    }
    for (n, row) in rows.iter().skip(*top).take(list_h).enumerate() {
        let y = 3 + n;
        match row {
            Row::Gap => {}
            Row::Header(g) => f += &format!("\x1b[{y};3H\x1b[1m{}{}{RESET}", c.muted, g.name().to_uppercase()),
            Row::Item(i) => {
                let e = shown[*i];
                let keys = e.keys.join("  ");
                let key_w = width(&keys).min(cols / 2);
                let desc_w = cols.saturating_sub(key_w + 8);
                let on = *i == sel;
                let (bg, mark) = if on { (c.sel_bg.as_str(), format!("{}▸{RESET}{}", c.accent, c.sel_bg)) } else { ("", " ".to_string()) };
                let runnable = if (e.run.is_some() || on_enter(e).is_some()) && on { format!(" {}↵", c.dim) } else { String::new() };
                // What is in effect, after the text and never cut by it.
                let current_w = if e.current.is_empty() { 0 } else { width(e.current) + 2 };
                let current = if e.current.is_empty() { String::new() } else { format!("  {}{}{}", c.accent, e.current, c.text) };
                f += &format!("\x1b[{y};1H{bg}\x1b[2K {mark} {}{}{current}{runnable}", c.text, clip(&e.desc, desc_w.saturating_sub(current_w)));
                f += &format!("\x1b[{y};{}H{bg}{}{}{RESET}", cols.saturating_sub(key_w + 1), c.accent, clip(&keys, key_w));
            }
        }
    }
    if !footer.is_empty() {
        let first = height + 1 - footer.len();
        for (n, line) in footer.iter().enumerate() {
            let color = if n == 0 { &c.text } else if n + 1 == footer.len() { &c.dim } else { &c.accent };
            f += &format!("\x1b[{};1H\x1b[2K\x1b[{};2H{}{}{RESET}", first + n, first + n, color, clip(line, cols.saturating_sub(2)));
        }
        out(&f);
        return;
    }
    let tab = shown.get(sel).is_some_and(|e| changeable(&e.id));
    // A key that works in its own pane or window: what Enter does with it, there.
    // One you can change (an editor action) says Tab too.
    let elsewhere = shown.get(sel).filter(|e| e.run.is_none()).and_then(|e| Some((on_enter(e), works_in(&e.id)?, e.keys.first()?.clone())));
    let elsewhere_hint;
    let hint = match shown.get(sel) {
        Some(_) if elsewhere.is_some() => {
            let (enter, place, key) = elsewhere.unwrap_or((None, "", String::new()));
            let does = match enter {
                Some(OnEnter::Press { .. }) => trf!("Enter presses {key} {place}", "Enter presiona {key} {place}"),
                Some(OnEnter::Open("mirador")) => trf!("{key} works {place}; Enter opens Mirador", "{key} funciona {place}; Enter abre Mirador"),
                Some(OnEnter::Open(_)) => trf!("{key} works {place}; Enter opens the variables, where a table opens",
                                               "{key} funciona {place}; Enter abre las variables, donde se abre una tabla"),
                // A key herdr can't press for you.
                None => trf!("{key} works {place}, not from here", "{key} funciona {place}, no desde aquí"),
            };
            elsewhere_hint = if tab {
                trf!("{does} · ↑↓ select · Tab change key · Esc close", "{does} · ↑↓ elegir · Tab cambiar tecla · Esc cerrar")
            } else {
                trf!("{does} · ↑↓ select · Esc close", "{does} · ↑↓ elegir · Esc cerrar")
            };
            elsewhere_hint.as_str()
        }
        Some(e) if e.run.is_some() && tab => tr("↑↓ select · Enter run · Tab change key · Esc close · type to search",
                                                "↑↓ elegir · Enter ejecutar · Tab cambiar tecla · Esc cerrar · escribe para buscar"),
        Some(_) if tab => tr("↑↓ select · Tab change key · Esc close · type to search", "↑↓ elegir · Tab cambiar tecla · Esc cerrar · escribe para buscar"),
        Some(e) if e.run.is_some() => tr("↑↓ select · Enter run · Esc close · type to search", "↑↓ elegir · Enter ejecutar · Esc cerrar · escribe para buscar"),
        Some(_) => tr("↑↓ select · Esc close · type to search", "↑↓ elegir · Esc cerrar · escribe para buscar"),
        None => tr("Esc clears the search", "Esc borra la búsqueda"),
    };
    f += &format!("\x1b[{};2H{}{}{RESET}", height, c.dim, clip(hint, cols.saturating_sub(2)));
    out(&f);
}

/// The lines under the palette while you change a shortcut.
fn changing(e: &Entry, prefix: &str, problem: &str) -> Vec<String> {
    let now = if e.keys.is_empty() { tr("no key", "sin tecla").to_string() } else { e.keys.join(", ") };
    let how = if e.id.starts_with("herdr:") {
        trf!("Press the key that goes after {prefix} (for {prefix} u, just u)", "Presiona la tecla que va después de {prefix} (para {prefix} u, solo u)")
    } else {
        tr("Press the new shortcut, with ctrl or alt, or an F key", "Presiona el atajo nuevo, con ctrl o alt, o una tecla F").to_string()
    };
    let mut lines = vec![trf!("Change “{}” (now {now})", "Cambiar «{}» (ahora {now})", e.desc), how];
    if !problem.is_empty() {
        lines.push(problem.to_string());
    }
    lines.push(tr("Backspace Corral's default · Esc cancel", "Backspace la de Corral · Esc cancelar").into());
    lines
}

/// A message from changing a key, said for the palette (there is no --force here).
fn for_palette(msg: String) -> String {
    msg.replace("; use another key or --force", "; press another key").replace("; usa otra tecla o --force", "; presiona otra tecla")
}

fn palette() -> Result<(), String> {
    let mut all = entries();
    let Some(scr) = Screen::enter(true) else { return Err(tr("not a terminal", "no hay una terminal").into()) };
    let c = Colors::load();
    let prefix = herdr_bindings(&std::fs::read_to_string(herdr_config_path()).unwrap_or_default()).0;
    let (mut q, mut sel, mut top, mut dirty) = (String::new(), 0usize, 0usize, true);
    let mut chosen: Option<Chosen> = None;
    // Changing a shortcut (Tab): its id, and what went wrong with the last key pressed.
    let mut change: Option<(String, String)> = None;
    let mut note: Vec<String> = Vec::new();
    loop {
        let shown = filter(&all, &q);
        sel = sel.min(shown.len().saturating_sub(1));
        if dirty && !scr.has_input() {
            let (cols, rows) = scr.size();
            let footer = match &change {
                Some((id, problem)) => all.iter().find(|e| &e.id == id).map(|e| changing(e, &prefix, problem)).unwrap_or_default(),
                None => note.clone(),
            };
            draw(&c, cols, rows, &q, &shown, all.len(), sel, &mut top, &footer);
            dirty = false;
        }
        let Some(k) = scr.key(300) else { continue };
        dirty = true;
        if let Some((id, _)) = change.clone() {
            let result = match k.as_str() {
                "esc" | "quit" => {
                    change = None;
                    continue;
                }
                "backspace" => reset_key(&id),
                key => match pressed(key, id.starts_with("herdr:")).and_then(|spec| set_key(&id, &spec, false)) {
                    Ok(msg) => Ok(msg),
                    Err(e) => {
                        change = Some((id, for_palette(e)));
                        continue;
                    }
                },
            };
            change = None;
            note = vec![for_palette(result.unwrap_or_else(|e| e)), tr("Any key goes on", "Cualquier tecla sigue").into()];
            all = entries();
            continue;
        }
        if !note.is_empty() {
            note.clear();
            continue;
        }
        let last = shown.len().saturating_sub(1);
        match k.as_str() {
            "\t" => match shown.get(sel).filter(|e| changeable(&e.id)) {
                Some(e) => change = Some((e.id.clone(), String::new())),
                None => dirty = false,
            },
            "quit" => break,
            "esc" if q.is_empty() => break,
            "esc" | "\u{15}" => (q, sel, top) = (String::new(), 0, 0),
            "up" => sel = sel.saturating_sub(1),
            "down" => sel = (sel + 1).min(last),
            "pgup" => sel = sel.saturating_sub(10),
            "pgdn" => sel = (sel + 10).min(last),
            "home" => sel = 0,
            "end" => sel = last,
            "backspace" => {
                q.pop();
                (sel, top) = (0, 0);
            }
            "enter" => {
                let Some(e) = shown.get(sel) else {
                    dirty = false;
                    continue;
                };
                // Its action; else its key, pressed in its pane; else the window it works in.
                let action = |id: &str| all.iter().find(|a| a.id == format!("herdr:{id}")).and_then(|a| a.run.clone());
                if let Some(run) = e.run.clone() {
                    chosen = Some(Chosen::Run(run));
                    break;
                }
                match on_enter(e) {
                    Some(OnEnter::Press { label, key }) => match pane_here(label) {
                        Some(pane) => {
                            chosen = Some(Chosen::Press(pane, key));
                            break;
                        }
                        // Without the variables pane, they open over the terminal.
                        None if label == "corral:vars" => {
                            chosen = action("vars").map(Chosen::Run);
                            break;
                        }
                        None => {
                            let missing = if label == "corral:r" {
                                tr("Corral's R console isn't open here: its keys work there", "La consola de R de Corral no está abierta aquí: sus teclas funcionan ahí")
                            } else {
                                tr("There's no script editor here: “Layout: add the script editor above the console” adds it",
                                   "No hay editor de scripts aquí: «Layout: agregar el editor de scripts sobre la consola» lo agrega")
                            };
                            note = vec![missing.into(), tr("Any key goes on", "Cualquier tecla sigue").into()];
                        }
                    },
                    Some(OnEnter::Open(id)) => {
                        chosen = action(id).map(Chosen::Run);
                        break;
                    }
                    None => dirty = false,
                }
            }
            m if m.starts_with("mouse:") => {
                let b: Vec<&str> = m.split(':').collect();
                match b.get(1).copied() {
                    Some("64") => sel = sel.saturating_sub(3),
                    Some("65") => sel = (sel + 3).min(last),
                    _ => {}
                }
            }
            ch if ch.chars().count() == 1 && !ch.chars().next().is_some_and(char::is_control) => {
                q.push_str(ch);
                (sel, top) = (0, 0);
            }
            _ => dirty = false,
        }
    }
    drop(scr);
    match chosen {
        Some(Chosen::Run((id, args))) => run_action(&id, &args),
        Some(Chosen::Press(pane, key)) => press_later(&pane, &key),
        None => {}
    }
    Ok(())
}

/// Run a plugin action once the popup has closed, so it acts on the pane you were in.
fn run_action(id: &str, args: &[String]) {
    if std::env::var("HERDR_ENV").as_deref() == Ok("1") || std::env::var_os("HERDR_SOCKET_PATH").is_some() {
        let script = format!(
            "sleep 0.25; for i in 1 2 3 4 5 6; do herdr plugin action invoke {id} --plugin corral >/dev/null 2>&1 && break; sleep 0.2; done");
        let mut cmd = Command::new("sh");
        cmd.args(["-c", &script])
            .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        // Its own session before it runs: when the popup closes, the hangup that
        // goes to the popup's processes must not reach this one.
        // SAFETY: setsid() is async-signal-safe and touches nothing of the parent.
        unsafe {
            cmd.pre_exec(|| {
                setsid();
                Ok(())
            });
        }
        let _ = cmd.spawn();
    } else {
        let _ = Command::new(std::env::current_exe().unwrap_or_else(|_| "corral".into())).args(args).status();
    }
}

// --------------------------------------------------------------------------- list and change

fn print_list(all: &[Entry]) {
    let mut group = None;
    for e in all {
        if group != Some(e.group) {
            println!("{}{}", if group.is_none() { "" } else { "\n" }, e.group.name());
            group = Some(e.group);
        }
        let keys = if e.keys.is_empty() { tr("(no shortcut)", "(sin atajo)").to_string() } else { e.keys.join(", ") };
        let current = if e.current.is_empty() { String::new() } else { format!("  {}", e.current) };
        println!("  {:<26} {}{current}  [{}]", keys, e.desc, e.id);
    }
}

fn to_json(all: &[Entry]) -> Value {
    Value::Arr(all.iter().map(|e| obj(vec![
        ("group", e.group.name().into()),
        ("keys", Value::Arr(e.keys.iter().map(|k| k.as_str().into()).collect())),
        ("description", e.desc.as_str().into()),
        ("id", e.id.as_str().into()),
        ("runnable", e.run.is_some().into()),
        // "active": the console in view runs by it; "global": the global value, while the
        // console runs by a stricter one.
        ("in_effect", match e.current {
            "" => false.into(),
            c if c == tr("● global", "● global") => "global".into(),
            _ => "active".into(),
        }),
        ("changeable", changeable(&e.id).into()),
    ])).collect())
}

/// `KEY` as herdr writes it: what comes after the prefix (`t`, `shift+k`) or the whole shortcut.
fn herdr_key_spec(prefix: &str, key: &str) -> String {
    let key = key.trim().to_lowercase();
    if let Some(rest) = key.strip_prefix(&format!("{prefix} ")).or_else(|| key.strip_prefix(&format!("{prefix}+"))) {
        return format!("prefix+{}", rest.replace('-', "minus"));
    }
    if key.starts_with("prefix+") {
        return key;
    }
    format!("prefix+{}", if key == "-" { "minus".to_string() } else { key })
}

fn change_herdr(action: &str, key: &str, force: bool) -> Result<String, String> {
    let actions = plugin_actions();
    let Some((_, title, _)) = actions.iter().find(|a| a.0 == action) else {
        return Err(trf!("there is no action herdr:{action}; `corral keys --list` shows the ones there are",
                        "no hay una acción herdr:{action}; `corral keys --list` muestra las que hay"));
    };
    let path = herdr_config_path();
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let (prefix, binds) = herdr_bindings(&text);
    let spec = herdr_key_spec(&prefix, key);
    let command = format!("corral.{action}");
    if !force {
        if let Some(rest) = spec.strip_prefix("prefix+") {
            if HERDR_DEFAULTS.contains(&rest) {
                return Err(trf!("{} is already one of herdr's own shortcuts (see {prefix} ?); use another key or --force",
                                "{} ya es un atajo propio de herdr (ver {prefix} ?); usa otra tecla o --force", herdr_key(&prefix, &spec)));
            }
        }
        if let Some(b) = binds.iter().find(|b| b.key == spec && b.command != command) {
            return Err(trf!("{} is already bound to {}; use another key or --force",
                            "{} ya está asignado a {}; usa otra tecla o --force", herdr_key(&prefix, &spec), b.command));
        }
    }
    let mut lines: Vec<String> = text.lines().map(String::from).collect();
    match binds.iter().find(|b| b.kind == "plugin_action" && b.command == command) {
        Some(Binding { key_line: Some(i), command_line, .. }) => {
            lines[*i] = format!("key = \"{spec}\"");
            // An older Corral may have written the action's old name.
            if let Some(j) = command_line {
                lines[*j] = format!("command = \"{command}\"");
            }
        }
        _ => {
            lines.push(String::new());
            lines.push("[[keys.command]]".into());
            lines.push(format!("key = \"{spec}\""));
            lines.push("type = \"plugin_action\"".into());
            lines.push(format!("command = \"{command}\""));
            lines.push(format!("description = \"{title}\""));
        }
    }
    std::fs::write(&path, lines.join("\n") + "\n").map_err(|e| format!("{}: {e}", path.display()))?;
    let reloaded = Command::new("herdr").args(["server", "reload-config"]).output().map(|o| o.status.success()).unwrap_or(false);
    Ok(format!("{} → {}{}", herdr_key(&prefix, &spec), action_label(action, title).1,
               if reloaded { tr(" (herdr already picked it up)", " (herdr ya lo tomó)") }
               else { tr(" (in herdr: ctrl+b shift+r to reload)", " (en herdr: ctrl+b shift+r para recargar)") }))
}

/// An editor key ("ctrl+e", "f6", "ctrl+shift+enter") as a binding of Fresh's config.
fn editor_binding(action: &str, key: &str) -> Result<Value, String> {
    let parts: Vec<String> = key.trim().to_lowercase().split('+').map(String::from).collect();
    let (k, mods) = parts.split_last().filter(|(k, _)| !k.is_empty()).ok_or(tr("the key is missing", "falta la tecla"))?;
    let mods: Vec<String> = mods.to_vec();
    let k = match k.as_str() {
        "/" if mods == ["ctrl"] => "7".to_string(),
        "-" => "minus".to_string(),
        "enter" => "Enter".to_string(),
        "tab" => "Tab".to_string(),
        f if f.starts_with('f') && f.len() > 1 && f[1..].chars().all(|c| c.is_ascii_digit()) => f.to_uppercase(),
        other => other.to_string(),
    };
    let mut pairs = vec![("key", Value::from(k.as_str()))];
    if !mods.is_empty() {
        pairs.push(("modifiers", Value::Arr(mods.iter().map(|m| m.as_str().into()).collect())));
    }
    pairs.push(("action", action.into()));
    Ok(obj(pairs))
}

/// Two editor bindings on the same key.
fn same_combo(a: &Value, b: &Value) -> bool {
    a.get("key") == b.get("key") && a.get("modifiers").arr() == b.get("modifiers").arr()
}

fn change_editor(action: &str, key: &str, force: bool) -> Result<String, String> {
    let path = fresh_config_path();
    let mut cfg = env::read_json(&path);
    let new = editor_binding(action, key)?;
    let same_key = |kb: &Value| same_combo(kb, &new);
    let mut list: Vec<Value> = cfg.get("keybindings").arr().to_vec();
    if let Some(other) = list.iter().find(|kb| same_key(kb) && kb.get("action").str() != Some(action)) {
        if !force {
            return Err(trf!("{} already does “{}” in the editor; use another key or --force",
                            "{} ya hace «{}» en el editor; usa otra tecla o --force",
                            fresh_key(&new), editor_desc(other.get("action").str().unwrap_or(""))));
        }
    }
    list.retain(|kb| kb.get("action").str() != Some(action) && !same_key(kb));
    list.push(new.clone());
    cfg.set("keybindings", Value::Arr(list));
    std::fs::write(&path, cfg.to_json_pretty(2)).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(trf!("{} → {} (close the editor with Ctrl+Q and open it again to use it)",
            "{} → {} (cierra el editor con Ctrl+Q y vuelve a abrirlo para usarlo)", fresh_key(&new), editor_desc(action)))
}

// --------------------------------------------------------------------------- your keys

/// The keys you changed (Tab in the palette, `corral keys --change`), by id:
/// "herdr:toggle" -> "prefix+u", "editor:corral_run_line" -> "ctrl+e". They live
/// in Corral's config, so the installer puts them back when Corral updates.
pub fn own_keys() -> Value {
    env::config().get("keys").clone()
}

fn remember(id: &str, key: Option<&str>) {
    let mut cfg = env::config();
    let mut keys = match cfg.get("keys") {
        v @ Value::Obj(_) => v.clone(),
        _ => Value::obj(),
    };
    match key {
        Some(k) => keys.set(id, k.into()),
        None => keys.remove(id),
    }
    if matches!(&keys, Value::Obj(items) if items.is_empty()) {
        cfg.remove("keys");
    } else {
        cfg.set("keys", keys);
    }
    crate::theme::write_config(&cfg);
}

/// herdr's shortcuts as Corral ships them (`[[keys.command]]` tables) with your
/// keys on top: yours replace the default, and an action that ships without a
/// key gets one. A default on a key you took for another action gives it up.
pub fn apply_herdr(wanted: Vec<Value>, own: &Value) -> Vec<Value> {
    let Value::Obj(items) = own else { return wanted };
    let mine: Vec<(String, String)> = items.iter()
        .filter_map(|(id, k)| Some((format!("corral.{}", id.strip_prefix("herdr:")?), k.str()?.to_string()))).collect();
    let mut out: Vec<Value> = wanted.into_iter()
        .filter(|k| {
            let command = k.get("command").str().unwrap_or("");
            mine.iter().any(|(c, _)| c == command) || !mine.iter().any(|(_, key)| Some(key.as_str()) == k.get("key").str())
        })
        .collect();
    let titles = plugin_actions();
    for (command, key) in &mine {
        match out.iter_mut().find(|k| k.get("command").str() == Some(command.as_str())) {
            Some(k) => k.set("key", key.as_str().into()),
            None => {
                let id = command.trim_start_matches("corral.");
                let title = titles.iter().find(|a| a.0 == id).map(|a| a.1.clone()).unwrap_or_else(|| format!("Corral: {id}"));
                out.push(obj(vec![("key", key.as_str().into()), ("type", "plugin_action".into()),
                                  ("command", command.as_str().into()), ("description", title.into())]));
            }
        }
    }
    out
}

/// The editor's shortcuts as Corral ships them, with your keys on top: an action
/// you changed keeps only your key, and any other binding on it goes.
pub fn apply_editor(list: Vec<Value>, own: &Value) -> Vec<Value> {
    let Value::Obj(items) = own else { return list };
    let mut out = list;
    for (id, key) in items {
        let (Some(action), Some(key)) = (id.strip_prefix("editor:"), key.str()) else { continue };
        let Ok(binding) = editor_binding(action, key) else { continue };
        out.retain(|kb| kb.get("action").str() != Some(action) && !same_combo(kb, &binding));
        out.push(binding);
    }
    out
}

/// Corral's default herdr key for an action (herdr/keys.example.toml), if it has one.
fn default_herdr_key(action: &str) -> Option<String> {
    let text = std::fs::read_to_string(env::repo().join("herdr/keys.example.toml")).ok()?;
    let command = format!("corral.{action}");
    crate::toml::parse(&text).ok()?.get("keys").get("command").arr().iter()
        .find(|k| k.get("command").str() == Some(command.as_str()))
        .and_then(|k| k.get("key").str().map(String::from))
}

/// Take a Corral action's whole `[[keys.command]]` entry out of herdr's config.
fn unbind_herdr(action: &str) -> Result<(), String> {
    let path = herdr_config_path();
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let (_, binds) = herdr_bindings(&text);
    let command = format!("corral.{action}");
    let Some(at) = binds.iter().find(|b| b.command == command).and_then(|b| b.key_line) else { return Ok(()) };
    let mut lines: Vec<&str> = text.lines().collect();
    let Some(start) = (0..=at).rev().find(|&j| lines[j].trim() == "[[keys.command]]") else { return Ok(()) };
    let mut end = start + 1;
    while end < lines.len() && !lines[end].trim().is_empty() && !lines[end].trim_start().starts_with(['[', '#']) {
        end += 1;
    }
    if end < lines.len() && lines[end].trim().is_empty() {
        end += 1;
    }
    lines.drain(start..end);
    std::fs::write(&path, lines.join("\n") + "\n").map_err(|e| format!("{}: {e}", path.display()))?;
    let _ = Command::new("herdr").args(["server", "reload-config"]).output();
    Ok(())
}

/// Give `id` (herdr:ACTION or editor:ACTION) the key `key`, and remember it.
pub fn set_key(id: &str, key: &str, force: bool) -> Result<String, String> {
    let (msg, saved) = match id.split_once(':') {
        Some(("herdr", a)) if a != "help" => {
            let (prefix, _) = herdr_bindings(&std::fs::read_to_string(herdr_config_path()).unwrap_or_default());
            (change_herdr(a, key, force)?, herdr_key_spec(&prefix, key))
        }
        Some(("editor", a)) => (change_editor(a, key, force)?, fresh_key(&editor_binding(a, key)?)),
        _ => return Err(trf!("{id} can't be changed in the configuration: it is part of Corral or of herdr",
                             "{id} no se cambia desde la configuración: es parte de Corral o de herdr")),
    };
    remember(id, Some(&saved));
    Ok(msg)
}

/// Back to Corral's default key for `id`, and forget yours.
pub fn reset_key(id: &str) -> Result<String, String> {
    let msg = match id.split_once(':') {
        Some(("herdr", a)) if a != "help" => match default_herdr_key(a) {
            Some(k) => change_herdr(a, &k, false)?,
            None => {
                unbind_herdr(a)?;
                trf!("{} has no key again, as Corral ships it", "{} vuelve a no tener tecla, como viene en Corral",
                     action_label(a, a).1)
            }
        },
        Some(("editor", a)) => {
            let defaults: Vec<Value> = env::read_json(&env::repo().join("fresh/config.json")).get("keybindings").arr().iter()
                .filter(|kb| kb.get("action").str() == Some(a)).cloned().collect();
            let path = fresh_config_path();
            let mut cfg = env::read_json(&path);
            let mut list: Vec<Value> = cfg.get("keybindings").arr().iter().filter(|kb| kb.get("action").str() != Some(a)).cloned().collect();
            let back: Vec<Value> = defaults.into_iter().filter(|d| !list.iter().any(|kb| same_combo(kb, d))).collect();
            let shown = back.iter().map(fresh_key).collect::<Vec<_>>().join(", ");
            list.extend(back);
            cfg.set("keybindings", Value::Arr(list));
            std::fs::write(&path, cfg.to_json_pretty(2)).map_err(|e| format!("{}: {e}", path.display()))?;
            trf!("{shown} → {} (close the editor with Ctrl+Q and open it again to use it)",
                 "{shown} → {} (cierra el editor con Ctrl+Q y vuelve a abrirlo para usarlo)", editor_desc(a))
        }
        _ => return Err(trf!("{id} can't be changed in the configuration: it is part of Corral or of herdr",
                             "{id} no se cambia desde la configuración: es parte de Corral o de herdr")),
    };
    remember(id, None);
    Ok(msg)
}

/// The key you pressed in the palette, as herdr writes it after its prefix
/// (`herdr`) or as the editor writes a whole shortcut.
fn pressed(key: &str, herdr: bool) -> Result<String, String> {
    let ctrl = |c: char| (c as u32) >= 1 && (c as u32) <= 26 && !matches!(c, '\t' | '\n' | '\r' | '\x08');
    let mut chars = key.chars();
    let single = match (chars.next(), chars.next()) {
        (Some(c), None) => Some(c),
        _ => None,
    };
    let spec = match (single, key) {
        (Some(c), _) if ctrl(c) => format!("ctrl+{}", (b'a' + (c as u8) - 1) as char),
        (_, k) if k.starts_with("alt+") || (k.starts_with('f') && k.len() > 1 && k[1..].chars().all(|d| d.is_ascii_digit())) => k.to_lowercase(),
        _ if !herdr => return Err(tr("in the editor, use a key with ctrl or alt, or an F key",
                                     "en el editor, usa una tecla con ctrl o alt, o una tecla F").into()),
        (Some('\t'), _) => "tab".into(),
        (Some(' '), _) => "space".into(),
        (Some('-'), _) => "minus".into(),
        (Some(c), _) if c.is_ascii_uppercase() => format!("shift+{}", c.to_ascii_lowercase()),
        (Some(c), _) if !c.is_control() => c.to_string(),
        (_, "backtab") => "shift+tab".into(),
        (_, k @ ("enter" | "up" | "down" | "left" | "right" | "home" | "end" | "pgup" | "pgdn")) => k.into(),
        _ => return Err(tr("that key can't be used here; try another", "esa tecla no se puede usar aquí; prueba otra").into()),
    };
    Ok(spec)
}

fn open_popup() -> bool {
    crate::vars::open_popup("keys", &[]).is_ok()
}

fn usage() -> &'static str {
    tr("usage: corral keys [--list | --json | --change ID KEY [--force] | --reset ID]",
       "uso: corral keys [--list | --json | --change ID TECLA [--force] | --reset ID]")
}

pub fn run(args: &[String], popup: bool) -> Result<(), String> {
    if env::wants_help(args) {
        println!("{}", usage());
        return Ok(());
    }
    let has = |f: &str| args.iter().any(|a| a == f);
    if has("--json") {
        println!("{}", to_json(&entries()).to_json_pretty(1));
        return Ok(());
    }
    if has("--list") {
        print_list(&entries());
        return Ok(());
    }
    if has("--change") {
        let rest: Vec<&String> = args.iter().filter(|a| !a.starts_with("--")).collect();
        let (Some(id), Some(key)) = (rest.first(), rest.get(1)) else {
            return Err(tr("usage: corral keys --change ID KEY [--force]   (corral keys --list shows the IDs)",
                          "uso: corral keys --change ID TECLA [--force]   (los ID salen en corral keys --list)").into());
        };
        println!("{}", set_key(id, key, has("--force"))?);
        return Ok(());
    }
    if has("--reset") {
        let rest: Vec<&String> = args.iter().filter(|a| !a.starts_with("--")).collect();
        let Some(id) = rest.first() else {
            return Err(tr("usage: corral keys --reset ID   (corral keys --list shows the IDs)",
                          "uso: corral keys --reset ID   (los ID salen en corral keys --list)").into());
        };
        println!("{}", reset_key(id)?);
        return Ok(());
    }
    // Inside herdr the palette opens as a popup over everything; here, or from the popup, it runs inline.
    if !popup && std::env::var("HERDR_ENV").as_deref() == Ok("1") && open_popup() {
        return Ok(());
    }
    palette()
}

#[cfg(test)]
mod tests {
    /// A key the palette only describes says where it works; an action, nothing (Enter runs it).
    #[test]
    fn pane_keys_say_where_they_work() {
        assert_eq!(works_in("table:10"), Some(tr("in the table viewer (View)", "en el visor de tablas (View)")));
        assert_eq!(works_in("vars:4"), Some(tr("in the variables pane", "en el panel de variables")));
        assert_eq!(works_in("mirador-table:3"), works_in("mirador:1"));
        assert!(works_in("editor-fixed:2").is_some() && works_in("console:1").is_some());
        assert!(works_in("editor:corral_run_line").is_some(), "one you can change says where too");
        assert_eq!(works_in("herdr:mirador"), None, "an action: Enter runs it");
    }

    /// The popup that says why an action failed names it as the palette does.
    #[test]
    fn a_failed_action_is_named_as_the_palette_shows_it() {
        let render = ACTIONS.iter().find(|a| a.0 == "quarto-render").unwrap();
        assert_eq!(action_text("quarto-render").as_deref(), Some(tr(render.2, render.3)));
        assert_eq!(action_text("no-such-action"), None);
    }

    /// Enter on a key the palette describes presses it in its pane, as herdr names keys,
    /// or opens the window where it works.
    #[test]
    fn enter_presses_a_key_in_its_pane() {
        let e = |id: &str, keys: &[&str]| Entry { group: Group::Editor, keys: keys.iter().map(|k| k.to_string()).collect(),
                                                  desc: String::new(), id: id.into(), run: None, current: "" };
        assert_eq!(on_enter(&e("editor:corral_run_file", &["F5", "ctrl+shift+enter"])), Some(OnEnter::Press { label: "corral:script", key: "f5".into() }));
        assert_eq!(on_enter(&e("editor:corral_run_chunk", &["ctrl+alt+c"])), Some(OnEnter::Press { label: "corral:script", key: "ctrl+alt+c".into() }));
        assert_eq!(on_enter(&e("console:3", &["↑", "↓"])), Some(OnEnter::Press { label: "corral:r", key: "up".into() }));
        assert_eq!(on_enter(&e("vars:1", &["←", "→", "1–5"])), Some(OnEnter::Press { label: "corral:vars", key: "left".into() }));
        assert_eq!(on_enter(&e("mirador:2", &["c"])), Some(OnEnter::Open("mirador")));
        assert_eq!(on_enter(&e("table:3", &["s"])), Some(OnEnter::Open("vars")));
        assert_eq!(on_enter(&e("herdr:help", &["ctrl+b ?"])), None);
        assert_eq!(on_enter(&e("profile-custom", &[])), None);
        for (shown, named) in [("1–5", "1"), ("G", "G"), ("F12", "f12"), ("ctrl+F5", "ctrl+f5"), ("alt+enter", "alt+enter"), ("esc", "esc"), ("/", "/"),
                               ("ctrl+/", "ctrl+/"), ("backtab", "shift+tab"), ("alt+backtab", "alt+shift+tab"), ("shift+backtab", "shift+tab")] {
            assert_eq!(herdr_name(shown).as_deref(), Some(named));
        }
        for shown in ["pgdn", "pgup", "home", "ctrl+end", "pageup", "delete", "alt+insert"] {
            assert_eq!(herdr_name(shown), None, "send-keys doesn't take {shown}");
        }
        // Every key the palette lists for the editor, the console and the variables pane
        // has its first one pressed: none is a key send-keys refuses. The editor's, as
        // Corral's editor configuration ships them.
        for e in entries().iter().filter(|e| ["editor-fixed", "console", "vars"].contains(&e.id.split(':').next().unwrap_or(""))) {
            assert!(matches!(on_enter(e), Some(OnEnter::Press { .. })), "Enter does nothing on {} ({:?})", e.id, e.keys);
        }
        let shipped = crate::json::parse(include_str!("../../fresh/config.json")).unwrap();
        for kb in shipped.get("keybindings").arr() {
            assert!(herdr_name(&fresh_key(kb)).is_some(), "send-keys doesn't take the editor's {}", fresh_key(kb));
        }
    }

    use super::*;
    use crate::profile::{InEffect, Mix, Project};

    fn mix(access: &'static str, output: &'static str, profile: &'static str) -> Mix {
        Mix { access, output, profile }
    }
    const OPEN: Mix = Mix { access: "on", output: "full", profile: "open" };
    const STANDARD: Mix = Mix { access: "ask", output: "full", profile: "standard" };
    const SENSITIVE: Mix = Mix { access: "ask", output: "structure", profile: "sensitive" };

    /// The Security and Agent entries as the palette lists them, marked for `now`:
    /// (id, mark, description).
    fn marked(now: &InEffect, audit: Option<i64>, agent: &str) -> Vec<(String, &'static str, String)> {
        marked_with(now, audit, agent, true, &[])
    }

    fn marked_with(now: &InEffect, audit: Option<i64>, agent: &str, notice: bool, allows: &[String]) -> Vec<(String, &'static str, String)> {
        let mut list: Vec<Entry> = ACTIONS.iter().filter(|a| matches!(a.1, Group::Security | Group::Agent)).map(|a| Entry {
            group: a.1, keys: Vec::new(), desc: a.2.into(), id: format!("herdr:{}", a.0), run: Some((a.0.into(), Vec::new())), current: "",
        }).collect();
        mark(&mut list, now, audit, agent, notice, allows, None);
        list.into_iter().map(|e| (e.id.trim_start_matches("herdr:").to_string(), e.current, e.desc)).collect()
    }

    /// The Update entries as the palette lists them, given the version an update replaced.
    fn updates(previous: Option<&str>) -> Vec<(String, String)> {
        let mut list: Vec<Entry> = ACTIONS.iter().filter(|a| a.0.starts_with("update")).map(|a| Entry {
            group: a.1, keys: Vec::new(), desc: a.2.into(), id: format!("herdr:{}", a.0), run: Some((a.0.into(), Vec::new())), current: "",
        }).collect();
        let now = InEffect { global: STANDARD, console: STANDARD, project: None };
        mark(&mut list, &now, Some(90), "claude", true, &[], previous);
        list.into_iter().map(|e| (e.id.trim_start_matches("herdr:").to_string(), e.desc)).collect()
    }

    #[test]
    fn the_palette_offers_the_previous_version_only_after_an_update() {
        assert!(!updates(None).iter().any(|(id, _)| id == "update-previous"), "nothing to go back to");
        assert!(updates(None).iter().any(|(id, _)| id == "update"));
        let list = updates(Some("0.3.9"));
        let back = list.iter().find(|(id, _)| id == "update-previous").expect("the entry shows");
        assert!(back.1.contains("0.3.9"), "{back:?}");
    }

    #[test]
    fn the_editors_keys_name_their_buttons_while_it_shows_them() {
        assert!(palette_editor_desc("corral_run_chunk", true).contains(tr("Run Cell", "Ejecutar chunk")));
        assert!(palette_editor_desc("corral_run_above", true).contains(tr("Run Above", "Ejecutar arriba")));
        assert!(palette_editor_desc("corral_run_file", true).starts_with(tr("Run the whole file", "Ejecutar el archivo completo")),
                "the palette's live test searches it");
        assert!(palette_editor_desc("corral_run_line", true).contains('▷'));
        // Without buttons, the actions as they were; actions with no button, the same either way.
        for a in ["corral_run_line", "corral_run_file", "corral_run_chunk", "corral_run_above"] {
            assert_eq!(palette_editor_desc(a, false), editor_desc(a));
        }
        assert_eq!(palette_editor_desc("corral_save", true), editor_desc("corral_save"));
    }

    #[test]
    fn the_palette_marks_whether_the_editor_shows_its_buttons() {
        let buttons = |on: bool| -> Vec<(String, &'static str)> {
            let mut list: Vec<Entry> = ACTIONS.iter().filter(|a| a.0.starts_with("editor-buttons-")).map(|a| Entry {
                group: a.1, keys: Vec::new(), desc: a.2.into(), id: format!("herdr:{}", a.0), run: Some((a.0.into(), Vec::new())), current: "",
            }).collect();
            mark_buttons(&mut list, on);
            list.into_iter().map(|e| (e.id.trim_start_matches("herdr:").to_string(), e.current)).collect()
        };
        assert_eq!(buttons(true), pairs(&[("editor-buttons-on", "●"), ("editor-buttons-off", "")]));
        assert_eq!(buttons(false), pairs(&[("editor-buttons-on", ""), ("editor-buttons-off", "●")]));
    }

    /// Each reviewer action sets the reviewer and the model its id names, so herdr's own
    /// palette, which shows them all, never pairs a model with the other reviewer.
    #[test]
    fn each_reviewer_action_names_its_model() {
        let acts: Vec<_> = plugin_actions().into_iter().filter(|a| a.0.starts_with("reviewer-")).collect();
        assert_eq!(acts.len(), ACTIONS.iter().filter(|a| a.0.starts_with("reviewer-")).count());
        for (id, _, args) in acts {
            let rest = id.strip_prefix("reviewer-").unwrap();
            let (tool, model) = rest.split_once('-').unwrap_or((rest, "default"));
            assert_eq!(args, ["config", "review_agent", tool, model], "{id}");
        }
    }

    /// The reviewer and model in effect are marked, auto's choice too; a reviewer's other
    /// models show only when it is installed.
    #[test]
    fn the_palette_marks_the_reviewer_and_its_model() {
        use crate::review::{Reviewer, Tool};
        let marks = |tool: Tool, model: Option<&str>, has: &[&str]| -> Vec<(String, &'static str)> {
            let mut list: Vec<Entry> = ACTIONS.iter().filter(|a| a.0.starts_with("reviewer-")).map(|a| Entry {
                group: a.1, keys: Vec::new(), desc: a.2.into(), id: format!("herdr:{}", a.0), run: Some((a.0.into(), Vec::new())), current: "",
            }).collect();
            mark_reviewer(&mut list, &Reviewer { tool, model: model.map(String::from) }, |p| has.contains(&p));
            list.into_iter().map(|e| (e.id.trim_start_matches("herdr:").to_string(), e.current)).filter(|e| !e.1.is_empty() || e.0.ends_with("-low") || !e.0.contains('-') || e.0 == "reviewer-claude" || e.0 == "reviewer-agy").collect()
        };
        let both = ["claude", "agy"];
        let on = |l: &[(String, &'static str)]| l.iter().filter(|e| !e.1.is_empty()).map(|e| e.0.clone()).collect::<Vec<_>>();
        assert_eq!(on(&marks(Tool::Claude, None, &both)), ["reviewer-claude"]);
        assert_eq!(on(&marks(Tool::Claude, Some("opus"), &both)), ["reviewer-claude-opus"]);
        assert_eq!(on(&marks(Tool::Agy, Some(crate::review::AGY_MODEL), &both)), ["reviewer-agy"]);
        assert_eq!(on(&marks(Tool::Agy, Some("gemini-4-neon-low"), &both)), ["reviewer-agy-gemini-4-neon-low"]);
        // A model not among the entries, or a command of yours: nothing marked.
        assert!(on(&marks(Tool::Agy, Some("gemini-4-carbon-high"), &both)).is_empty());
        assert!(on(&marks(Tool::Command("my-reviewer".into()), None, &both)).is_empty());
        // Without agy, only its entry with its default model, so it can still be chosen.
        let ids = |l: Vec<(String, &'static str)>| l.into_iter().map(|e| e.0).collect::<Vec<_>>();
        let without_agy = ids(marks(Tool::Claude, None, &["claude"]));
        assert!(without_agy.contains(&"reviewer-agy".to_string()) && !without_agy.iter().any(|i| i.starts_with("reviewer-agy-")), "{without_agy:?}");
        assert!(without_agy.contains(&"reviewer-claude-opus".to_string()) || without_agy.iter().any(|i| i == "reviewer-claude"), "{without_agy:?}");
    }

    #[test]
    fn the_palette_marks_where_the_audit_log_is_copied() {
        let forward = |to: Option<&str>, digest: bool| -> Vec<(String, &'static str)> {
            let mut list: Vec<Entry> = ACTIONS.iter().filter(|a| a.0.starts_with("audit-forward-")).map(|a| Entry {
                group: a.1, keys: Vec::new(), desc: a.2.into(), id: format!("herdr:{}", a.0), run: Some((a.0.into(), Vec::new())), current: "",
            }).collect();
            mark_forward(&mut list, to, digest);
            list.into_iter().map(|e| (e.id.trim_start_matches("herdr:").to_string(), e.current)).collect()
        };
        assert_eq!(forward(None, false), pairs(&[("audit-forward-system", ""), ("audit-forward-off", "●"), ("audit-forward-line", "●"), ("audit-forward-digest", "")]));
        assert_eq!(forward(Some("system"), true), pairs(&[("audit-forward-system", "●"), ("audit-forward-off", ""), ("audit-forward-line", ""), ("audit-forward-digest", "●")]));
        // A command of your own is neither entry.
        assert_eq!(forward(Some("cat >> /srv/copy"), false), pairs(&[("audit-forward-system", ""), ("audit-forward-off", ""), ("audit-forward-line", "●"), ("audit-forward-digest", "")]));
    }

    #[test]
    fn the_palette_marks_whether_agents_hear_at_their_start() {
        let hint = |on: bool| -> Vec<(String, &'static str)> {
            let mut list: Vec<Entry> = ACTIONS.iter().filter(|a| a.0.starts_with("hint-")).map(|a| Entry {
                group: a.1, keys: Vec::new(), desc: a.2.into(), id: format!("herdr:{}", a.0), run: Some((a.0.into(), Vec::new())), current: "",
            }).collect();
            mark_hint(&mut list, on);
            list.into_iter().map(|e| (e.id.trim_start_matches("herdr:").to_string(), e.current)).collect()
        };
        assert_eq!(hint(true), pairs(&[("hint-on", "●"), ("hint-off", "")]));
        assert_eq!(hint(false), pairs(&[("hint-on", ""), ("hint-off", "●")]));
    }

    /// The marked entries: (id, mark).
    fn on(list: &[(String, &'static str, String)]) -> Vec<(String, &'static str)> {
        list.iter().filter(|(_, c, _)| !c.is_empty()).map(|(id, c, _)| (id.clone(), *c)).collect()
    }

    /// The text as the UI writes it in the language the tests run in (CORRAL_LANG).
    fn p(en: &'static str, es: &'static str) -> &'static str {
        if crate::i18n::es() { es } else { en }
    }

    fn pairs(items: &[(&str, &'static str)]) -> Vec<(String, &'static str)> {
        items.iter().map(|(id, c)| (id.to_string(), *c)).collect()
    }

    fn project(own: Option<&str>, applies: Option<&str>, without_own: Mix) -> Option<Project> {
        Some(Project { dir: PathBuf::from("/data/clinic"), own: own.map(String::from), applies: applies.map(String::from), without_own })
    }

    #[test]
    fn the_palette_marks_what_is_in_effect() {
        let standard = InEffect { global: STANDARD, console: STANDARD, project: None };
        let list = marked(&standard, Some(90), "claude");
        assert_eq!(on(&list), pairs(&[("profile-standard", p("● active", "● activo")), ("agents-ask", "●"), ("output-full", "●"), ("approval-notice-on", "●"), ("audit-90", "●"), ("agent-claude", "●")]));
        // Without a console here, no project entries: their action would have no folder.
        assert!(!list.iter().any(|(id, _, _)| id.starts_with("profile-project")), "{list:?}");
        // Kept forever: no audit entry is in effect; a shell in the agent's pane.
        let list = marked(&standard, None, "none");
        assert!(!on(&list).iter().any(|(id, _)| id.starts_with("audit-")));
        assert!(on(&list).contains(&("agent-none".into(), "●")));
    }

    #[test]
    fn the_palette_offers_to_forget_only_what_the_session_allowed() {
        let standard = InEffect { global: STANDARD, console: STANDARD, project: None };
        assert!(!marked(&standard, Some(90), "claude").iter().any(|(id, _, _)| id == "profile-forget"));
        let list = marked_with(&standard, Some(90), "claude", false, &["files".to_string()]);
        let forget = list.iter().find(|(id, _, _)| id == "profile-forget").expect("the entry shows");
        assert!(forget.2.contains(p("overwriting files", "sobrescribir archivos")), "{forget:?}");
        assert!(on(&list).contains(&("approval-notice-off".into(), "●")) && !on(&list).iter().any(|(id, _)| id == "approval-notice-on"));
    }

    #[test]
    fn a_mix_that_is_no_profile_shows_as_custom() {
        let review = mix("ask", "review", "custom");
        let list = marked(&InEffect { global: review, console: review, project: None }, Some(30), "codex");
        assert_eq!(on(&list), pairs(&[("profile-custom", p("● active", "● activo")), ("agents-ask", "●"), ("output-review", "●"), ("approval-notice-on", "●"), ("audit-30", "●"), ("agent-codex", "●")]));
        assert!(list[0].2.contains(p("you review results", "revisas los resultados")), "{:?}", list[0]);
        assert_eq!(list[1].0, "profile-open");
    }

    #[test]
    fn the_console_can_run_by_stricter_rules() {
        // Open globally, sensitive in the console (its project's profile, or its own mark):
        // what it runs by is active, and the global values say they are the global ones.
        let active = p("● active", "● activo");
        let list = marked(&InEffect { global: OPEN, console: SENSITIVE, project: project(Some("sensitive"), Some("sensitive"), OPEN) }, Some(90), "claude");
        assert_eq!(on(&list), pairs(&[("profile-open", "● global"), ("profile-sensitive", active), ("profile-project-sensitive", "●"),
                                      ("agents-ask", active), ("agents-on", "● global"), ("output-full", "● global"),
                                      ("output-structure", active), ("approval-notice-on", "●"), ("audit-90", "●"), ("agent-claude", "●")]));
        // A standard project under an open global profile: the standard profile is active.
        let list = marked(&InEffect { global: OPEN, console: STANDARD, project: project(Some("standard"), Some("standard"), OPEN) }, Some(90), "claude");
        let profiles: Vec<_> = on(&list).into_iter().filter(|(id, _)| id.starts_with("profile-")).collect();
        assert_eq!(profiles, pairs(&[("profile-open", "● global"), ("profile-standard", active)]));
        // Two mixes that are no profile: both shown, the console's active.
        let list = marked(&InEffect { global: mix("on", "review", "custom"), console: mix("ask", "review", "custom"), project: None }, Some(90), "claude");
        assert_eq!(on(&list)[..2], pairs(&[("profile-custom", "● global"), ("profile-custom", active)]));
    }

    #[test]
    fn the_project_is_named_by_its_folder() {
        let find = |list: &[(String, &'static str, String)], id: &str| list.iter().find(|e| e.0 == id).cloned();
        // Its own profile: removing it says what comes back, the global profile here.
        let own = InEffect { global: STANDARD, console: SENSITIVE, project: project(Some("sensitive"), Some("sensitive"), STANDARD) };
        let list = marked(&own, Some(90), "claude");
        assert_eq!(find(&list, "profile-project-sensitive").unwrap().2, p("Project clinic: sensitive in every session", "Proyecto clinic: sensible en cada sesión"));
        assert_eq!(find(&list, "profile-project-clear").unwrap().2,
                   p("Project clinic: remove its profile (back to standard)", "Proyecto clinic: quitar su perfil (vuelve al estándar)"));
        // A folder above is sensitive: removing this one's own leaves that one, not the global.
        let above = InEffect { project: project(Some("standard"), Some("sensitive"), SENSITIVE), ..own };
        assert_eq!(find(&marked(&above, Some(90), "claude"), "profile-project-clear").unwrap().2,
                   p("Project clinic: remove its profile (back to sensitive)", "Proyecto clinic: quitar su perfil (vuelve al sensible)"));
        // A folder's name can't send the terminal its own controls.
        let odd = InEffect { project: Some(Project { dir: PathBuf::from("/data/x\x1b[2Jy"), own: None, applies: None, without_own: STANDARD }), ..own };
        let shown = find(&marked(&odd, Some(90), "claude"), "profile-project-sensitive").unwrap().2;
        assert!(!shown.contains('\x1b') && shown.contains("x") && shown.contains("[2Jy"), "{shown:?}");
        // Sensitive only from a folder above: marked, and nothing to remove from here.
        let inherited = InEffect { global: STANDARD, console: SENSITIVE, project: project(None, Some("sensitive"), SENSITIVE) };
        let list = marked(&inherited, Some(90), "claude");
        assert_eq!(find(&list, "profile-project-sensitive").unwrap().1, "●");
        assert!(find(&list, "profile-project-clear").is_none(), "{list:?}");
    }

    #[test]
    fn the_key_you_press() {
        assert_eq!(pressed("u", true).unwrap(), "u");
        assert_eq!(pressed("U", true).unwrap(), "shift+u");
        assert_eq!(pressed(" ", true).unwrap(), "space");
        assert_eq!(pressed("-", true).unwrap(), "minus");
        assert_eq!(pressed("\t", true).unwrap(), "tab");
        assert_eq!(pressed("backtab", true).unwrap(), "shift+tab");
        assert_eq!(pressed("\u{5}", true).unwrap(), "ctrl+e");
        assert_eq!(pressed("f5", false).unwrap(), "f5");
        assert_eq!(pressed("alt+x", false).unwrap(), "alt+x");
        assert_eq!(pressed("\u{12}", false).unwrap(), "ctrl+r");
        assert!(pressed("u", false).is_err(), "a plain letter would stop you typing it in the editor");
    }

    fn herdr_entry(key: &str, command: &str) -> Value {
        obj(vec![("key", key.into()), ("type", "plugin_action".into()), ("command", command.into()), ("description", "d".into())])
    }

    #[test]
    fn your_herdr_keys_over_corrals() {
        let wanted = vec![herdr_entry("prefix+t", "corral.toggle"), herdr_entry("prefix+a", "corral.layout"), herdr_entry("prefix+y", "corral.switch")];
        let own = crate::json::parse(r#"{"herdr:toggle": "prefix+u", "herdr:switch": "prefix+a", "herdr:new-thing": "prefix+i"}"#).unwrap();
        let out = apply_herdr(wanted, &own);
        let key_of = |c: &str| out.iter().find(|k| k.get("command").str() == Some(c)).and_then(|k| k.get("key").str().map(String::from));
        assert_eq!(key_of("corral.toggle").as_deref(), Some("prefix+u"));
        assert_eq!(key_of("corral.switch").as_deref(), Some("prefix+a"));
        assert_eq!(key_of("corral.layout"), None, "layout gives up the key you took for switch");
        assert_eq!(key_of("corral.new-thing").as_deref(), Some("prefix+i"), "an action without a default key gets yours");
        assert_eq!(apply_herdr(vec![herdr_entry("prefix+t", "corral.toggle")], &Value::Null).len(), 1);
    }

    #[test]
    fn your_editor_keys_over_corrals() {
        let list = vec![editor_binding("corral_run_line", "ctrl+r").unwrap(), editor_binding("corral_run_line", "ctrl+enter").unwrap(),
                        editor_binding("corral_insert_pipe", "ctrl+e").unwrap(), editor_binding("corral_save", "ctrl+s").unwrap()];
        let own = crate::json::parse(r#"{"editor:corral_run_line": "ctrl+e", "herdr:toggle": "prefix+u"}"#).unwrap();
        let out = apply_editor(list, &own);
        let keys = |a: &str| out.iter().filter(|kb| kb.get("action").str() == Some(a)).map(fresh_key).collect::<Vec<_>>();
        assert_eq!(keys("corral_run_line"), ["ctrl+e"]);
        assert!(keys("corral_insert_pipe").is_empty(), "ctrl+e is yours now");
        assert_eq!(keys("corral_save"), ["ctrl+s"]);
    }

    #[test]
    fn herdr_keys() {
        let (prefix, binds) = herdr_bindings("[keys]\nprefix = \"ctrl+a\"\n\n[[keys.command]]\nkey = \"prefix+t\"\ntype = \"plugin_action\"\ncommand = \"corral.toggle\"\n");
        assert_eq!(prefix, "ctrl+a");
        assert_eq!(binds[0].command, "corral.toggle");
        assert_eq!(herdr_key(&prefix, &binds[0].key), "ctrl+a t");
        assert_eq!(herdr_key_spec("ctrl+b", "ctrl+b shift+k"), "prefix+shift+k");
        assert_eq!(herdr_key_spec("ctrl+b", "space"), "prefix+space");
        assert_eq!(norm("Gráfico"), "grafico");
    }

    /// A command of your own that opens lazygit, as herdr's example config has it (with its
    /// quotes escaped, or in a literal string), is the lazygit entry's key in the palette;
    /// a command that only mentions it is not.
    #[test]
    fn your_lazygit_key() {
        let text = "[[keys.command]]\nkey = \"prefix+alt+g\"\ntype = \"popup\"\n\
                    command = \"cd \\\"${HERDR_ACTIVE_PANE_CWD:-.}\\\" && exec lazygit\"\nwidth = \"90%\"\n\n\
                    [[keys.command]]\nkey = \"prefix+u\"\ntype = 'pane'\ncommand = '/usr/local/bin/lazygit -p \"$HOME/notes\"'\n";
        let (_, binds) = herdr_bindings(text);
        assert_eq!(binds[0].command, "cd \"${HERDR_ACTIVE_PANE_CWD:-.}\" && exec lazygit");
        assert_eq!((binds[1].kind.as_str(), binds[1].command.as_str()), ("pane", "/usr/local/bin/lazygit -p \"$HOME/notes\""));
        assert!(binds.iter().all(|b| runs(&b.command, "lazygit")));
        assert!(runs("lazygit", "lazygit") && runs("(cd ~/p; lazygit)", "lazygit"));
        assert!(!runs("echo lazygit-is-nice", "lazygit") && !runs("open https://github.com/jesseduffield/lazygit/releases", "lazygit"));
        assert_eq!(toml_str(r#"title = "a \\ b\tc""#, "title").as_deref(), Some("a \\ b\tc"));
        assert_eq!(toml_str("key = \"unclosed", "key"), None);
    }

    /// The lines of a multiline string are text: a `command = …` or a `[table]` written in a
    /// description is no binding's, so changing or removing a Corral key never takes yours.
    #[test]
    fn a_multiline_string_is_text() {
        let text = "[[keys.command]]\nkey = \"prefix+n\"\ntype = \"popup\"\ncommand = \"printf hello\"\n\
                    description = '''\nExample binding:\ncommand = 'corral.news'\n[[keys.command]]\n'''\n\n\
                    [[keys.command]]\nkey = \"prefix+t\"\ntype = \"plugin_action\"\ndescription = \"\"\"one line\"\"\"\n\
                    command = \"corral.toggle\"\n";
        let (_, binds) = herdr_bindings(text);
        let got: Vec<(&str, &str, Option<usize>)> = binds.iter().map(|b| (b.key.as_str(), b.command.as_str(), b.command_line)).collect();
        assert_eq!(got, [("prefix+n", "printf hello", Some(3)), ("prefix+t", "corral.toggle", Some(14))]);
        // An escaped quote before two more doesn't end a basic one; an escaped backslash does.
        let escaped = "[[keys.command]]\nkey = \"prefix+n\"\ntype = \"popup\"\ncommand = \"printf hello\"\n\
                       description = \"\"\"\nExample with an escaped quote: \\\"\"\"\ncommand = 'corral.lazygit'\n\
                       a backslash: \\\\\"\"\"\n[[keys.command]]\nkey = \"prefix+t\"\ncommand = \"corral.toggle\"\n";
        let (_, binds) = herdr_bindings(escaped);
        let got: Vec<(&str, &str)> = binds.iter().map(|b| (b.key.as_str(), b.command.as_str())).collect();
        assert_eq!(got, [("prefix+n", "printf hello"), ("prefix+t", "corral.toggle")]);
        assert_eq!((delimiters("x \\\"\"\"", "\"\"\""), delimiters("x \\\"\"\"\"", "\"\"\""), delimiters("'\\'''", "'''")), (0, 1, 1));
    }

    #[test]
    fn old_action_names() {
        // What an older Corral wrote into herdr's config reads as today's actions.
        let (_, binds) = herdr_bindings("[[keys.command]]\nkey = \"prefix+space\"\ntype = \"plugin_action\"\ncommand = \"corral.atajos\"\n");
        assert_eq!(binds[0].command, "corral.keys");
        assert_eq!(binds[0].command_line, Some(3));
        assert_eq!(current_command("corral.layout-codigo"), "corral.layout-code");
        assert_eq!(current_command("corral.toggle"), "corral.toggle");
    }
}
