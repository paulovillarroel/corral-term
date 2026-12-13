//! `corral settings` (Settings, in the palette): Corral's settings in a window with
//! tabs, the way herdr shows its own: ←→ or Tab change the tab, ↑↓ choose, Enter
//! applies, Esc closes. The palette keeps the actions; what stays set lives here.
//!
//! Each option runs what `corral config` or `corral profile` runs, so what an agent
//! changes still waits for your yes, and the window marks what is in effect as the
//! palette did: the console's stricter rules too, "active" and "global".

use crate::env;
use crate::i18n::tr;
use crate::json::{obj, Value};
use crate::shortcuts::{self, Entry};
use crate::term::{clip, out, Screen};
use crate::vars::Colors;
use std::process::{Command, Stdio};

const RESET: &str = "\x1b[0m";
const BOLD: &str = "\x1b[1m";

/// One option: its id, what applies it (`corral` and these), its text (English, Spanish).
struct Opt(&'static str, &'static [&'static str], &'static str, &'static str);

/// A setting: its heading (English, Spanish) and its options.
struct Setting(&'static str, &'static str, &'static [Opt]);

/// Lines under a setting's heading, by the heading's English text: (English, Spanish).
fn note(heading: &str) -> &'static [(&'static str, &'static str)] {
    match heading {
        "Who reviews, and with which model" => &[
            ("It can be another provider than your agent's: it gets the code and Corral's record, never the conversation.",
             "Puede ser otro proveedor que el de tu agente: recibe el código y el registro de Corral, nunca la conversación."),
            ("Any other, with a command of yours: corral config review_agent '…'",
             "Cualquier otro, con un comando tuyo: corral config review_agent '…'"),
        ],
        _ => &[],
    }
}

/// A tab: its name on the command line, its name shown (English, Spanish), its settings.
struct Tab(&'static str, &'static str, &'static str, &'static [Setting]);

const TABS: &[Tab] = &[
    Tab("agents", "agents", "agentes", &[
        Setting("The agent pane opens", "El panel del agente abre", &[
            Opt("agent-claude", &["config", "agent", "claude"], "Claude Code", "Claude Code"),
            Opt("agent-codex", &["config", "agent", "codex"], "Codex", "Codex"),
            Opt("agent-gemini", &["config", "agent", "gemini"], "Gemini CLI", "Gemini CLI"),
            Opt("agent-opencode", &["config", "agent", "opencode"], "opencode", "opencode"),
            Opt("agent-none", &["config", "agent", "none"], "none, a shell", "ninguno, una shell"),
        ]),
        Setting("At its start, the agent", "Al arrancar, el agente", &[
            Opt("hint-on", &["config", "agent_hint", "on"], "is told that Corral's consoles are there", "recibe un aviso de que las consolas de Corral están ahí"),
            Opt("hint-off", &["config", "agent_hint", "off"], "isn't told, it has only its skill", "no recibe aviso, solo tiene su skill"),
        ]),
    ]),
    Tab("security", "security", "seguridad", &[
        // The profiles first: each one a mix of the two settings below them.
        Setting("Profile", "Perfil", &[
            Opt("profile-open", &["profile", "open"], "open: run without asking, full results", "abierto: ejecutan sin preguntar, resultados completos"),
            Opt("profile-balanced", &["profile", "balanced"], "balanced: ask only for risky requests, full results",
                "equilibrado: preguntan solo por lo riesgoso, resultados completos"),
            Opt("profile-standard", &["profile", "standard"], "standard: ask before each request, full results",
                "estándar: preguntan antes de cada petición, resultados completos"),
            Opt("profile-sensitive", &["profile", "sensitive"], "sensitive: ask, results without values, no connections of its own",
                "sensible: preguntan, resultados sin valores, sin conexiones propias"),
        ]),
        Setting("The console's project", "El proyecto de la consola", &[
            Opt("profile-project-sensitive", &["profile", "sensitive", "--project"], "sensitive in every session", "sensible en cada sesión"),
            Opt("profile-project-clear", &["profile", "--project", "--clear"], "remove its profile", "quitar su perfil"),
        ]),
        Setting("An agent's requests to run code", "Las peticiones de un agente para ejecutar código", &[
            Opt("agents-ask", &["config", "agents", "ask"], "ask before each one", "preguntar antes de cada una"),
            Opt("agents-balanced", &["config", "agents", "balanced"], "ask only for risky ones", "preguntar solo por las riesgosas"),
            Opt("agents-on", &["config", "agents", "on"], "run without asking", "ejecutar sin preguntar"),
            Opt("agents-off", &["config", "agents", "off"], "blocked, agents can't run code", "bloqueadas, los agentes no ejecutan código"),
        ]),
        Setting("What an agent gets back", "Lo que recibe un agente", &[
            Opt("output-full", &["config", "agent_output", "full"], "the full results", "los resultados completos"),
            Opt("output-review", &["config", "agent_output", "review"], "the results once you review them", "los resultados, después de que los revisas"),
            Opt("output-structure", &["config", "agent_output", "structure"], "only the structure, without values", "solo la estructura, sin valores"),
        ]),
        Setting("When an approval waits", "Cuando una aprobación espera", &[
            Opt("approval-notice-on", &["config", "approval_notice", "on"], "a notice (on your desktop too)", "un aviso (también en tu escritorio)"),
            Opt("approval-notice-off", &["config", "approval_notice", "off"], "no notice, only the popup", "sin aviso, solo la ventana"),
        ]),
    ]),
    Tab("review", "review", "revisión", &[
        Setting("Who reviews, and with which model", "Quién revisa, y con qué modelo", &[
            Opt("reviewer-claude", &["config", "review_agent", "claude", "default"], "Claude Code, its default model (Anthropic's)",
                "Claude Code, con su modelo por defecto (de Anthropic)"),
            Opt("reviewer-claude-opus", &["config", "review_agent", "claude", "opus"], "Claude Code, with Opus", "Claude Code, con Opus"),
            Opt("reviewer-claude-sonnet", &["config", "review_agent", "claude", "sonnet"], "Claude Code, with Sonnet", "Claude Code, con Sonnet"),
            Opt("reviewer-claude-fable", &["config", "review_agent", "claude", "fable"], "Claude Code, with Fable", "Claude Code, con Fable"),
            Opt("reviewer-agy", &["config", "review_agent", "agy", "default"], "Antigravity, with Gemini 4 Neon High, its default (Google's model)",
                "Antigravity, con Gemini 4 Neon High, su modelo por defecto (de Google)"),
            Opt("reviewer-agy-gemini-4-neon-xhigh", &["config", "review_agent", "agy", "gemini-4-neon-xhigh"], "Antigravity, with Gemini 4 Neon XHigh (slower)",
                "Antigravity, con Gemini 4 Neon XHigh (más lenta)"),
            Opt("reviewer-agy-gemini-4-neon-medium", &["config", "review_agent", "agy", "gemini-4-neon-medium"], "Antigravity, with Gemini 4 Neon Medium (faster)",
                "Antigravity, con Gemini 4 Neon Medium (más rápida)"),
            Opt("reviewer-agy-gemini-4-neon-low", &["config", "review_agent", "agy", "gemini-4-neon-low"], "Antigravity, with Gemini 4 Neon Low (fastest)",
                "Antigravity, con Gemini 4 Neon Low (la más rápida)"),
        ]),
        Setting("Before an agent asks you to approve a script", "Antes de que un agente te pida aprobar un script", &[
            Opt("approval-review-on", &["config", "approval_review", "on"], "a second agent reviews it", "un segundo agente lo revisa"),
            Opt("approval-review-off", &["config", "approval_review", "off"], "no review, only when you ask for one", "sin revisión, solo cuando tú la pides"),
        ]),
        Setting("At the end of an agent's turn", "Al terminar el turno de un agente", &[
            Opt("turn-review-on", &["config", "turn_review", "on"], "a second agent reviews it, when it did more than look at the data",
                "un segundo agente lo revisa, cuando hizo más que mirar los datos"),
            Opt("turn-review-off", &["config", "turn_review", "off"], "no review", "sin revisión"),
        ]),
    ]),
    Tab("audit", "audit", "auditoría", &[
        Setting("Keep the audit log", "Guardar el registro de auditoría", &[
            Opt("audit-30", &["config", "audit_days", "30"], "30 days", "30 días"),
            Opt("audit-90", &["config", "audit_days", "90"], "90 days (the default)", "90 días (lo predeterminado)"),
            Opt("audit-365", &["config", "audit_days", "365"], "a year", "un año"),
        ]),
        Setting("A copy of each new line", "Una copia de cada línea nueva", &[
            Opt("audit-forward-system", &["config", "audit_forward", "system"], "in the system log, where programs running as you can't change it",
                "en el registro del sistema, donde los programas que corren como tú no pueden cambiarla"),
            Opt("audit-forward-otlp", &["config", "audit_forward", "otlp"], "in OpenTelemetry, through a collector on this machine (port 4318)",
                "en OpenTelemetry, a través de un colector en esta máquina (puerto 4318)"),
            Opt("audit-forward-off", &["config", "audit_forward", "off"], "none, only the log on this machine", "ninguna, solo el registro de esta máquina"),
        ]),
        Setting("What a copy gets", "Lo que recibe la copia", &[
            Opt("audit-forward-line", &["config", "audit_forward_content", "line"], "each whole line, the agents' code included",
                "cada línea completa, con el código de los agentes"),
            Opt("audit-forward-metadata", &["config", "audit_forward_content", "metadata"], "what each line says happened, without code, messages or file names",
                "lo que cada línea dice que pasó, sin código, mensajes ni nombres de archivos"),
            Opt("audit-forward-digest", &["config", "audit_forward_content", "digest"], "only each line's fingerprint (SHA-256), none of its code",
                "solo la huella de cada línea (SHA-256), nada de su código"),
        ]),
    ]),
    Tab("layout", "layout", "layout", &[
        Setting("A new layout starts with", "Un layout nuevo parte con", &[
            Opt("start-r", &["config", "start", "r"], "R", "R"),
            Opt("start-python", &["config", "start", "python"], "Python", "Python"),
        ]),
        Setting("Next to the layout", "Junto al layout", &[
            Opt("terminal-tab-on", &["config", "terminal_tab", "on"], "a terminal tab", "una pestaña terminal"),
            Opt("terminal-tab-off", &["config", "terminal_tab", "off"], "no terminal tab", "sin pestaña terminal"),
        ]),
        Setting("The script editor", "El editor de scripts", &[
            Opt("editor-buttons-on", &["config", "editor_buttons", "on"], "buttons to run the code, in the status bar and on each chunk",
                "botones para ejecutar el código, en la barra de estado y en cada chunk"),
            Opt("editor-buttons-off", &["config", "editor_buttons", "off"], "no buttons, the keys only", "sin botones, solo las teclas"),
        ]),
        Setting("If R or Python crashes", "Si R o Python se cae", &[
            Opt("checkpoints-on", &["config", "checkpoints", "on"], "keep the objects and plots", "conservar los objetos y gráficos"),
            Opt("checkpoints-off", &["config", "checkpoints", "off"], "keep no checkpoints", "no guardar respaldos"),
        ]),
        Setting("Mirador draws plots", "Mirador dibuja los gráficos", &[
            Opt("plot-size-window", &["config", "plot_size", "window"], "to fit its window", "al tamaño de su ventana"),
            Opt("plot-size-800", &["config", "plot_size", "800x500"], "at 800 × 500", "de 800 × 500"),
            Opt("plot-size-1000", &["config", "plot_size", "1000x650"], "at 1000 × 650", "de 1000 × 650"),
            Opt("plot-size-1200", &["config", "plot_size", "1200x800"], "at 1200 × 800", "de 1200 × 800"),
        ]),
    ]),
    Tab("general", "general", "general", &[
        Setting("Theme", "Tema", &[
            Opt("theme-dark-2026", &["config", "theme", "dark-2026"], "Dark 2026 (VS Code's and Positron's)", "Dark 2026 (el de VS Code y Positron)"),
            Opt("theme-herdr", &["config", "theme", "herdr"], "herdr's", "el de herdr"),
        ]),
        // Each language in itself.
        Setting("Language · Idioma", "Idioma · Language", &[
            Opt("language-en", &["config", "language", "en"], "English", "English"),
            Opt("language-es", &["config", "language", "es"], "español", "español"),
        ]),
        Setting("New versions of Corral", "Versiones nuevas de Corral", &[
            Opt("update-check-on", &["config", "update_check", "on"], "offer to install them, once a week at most", "ofrecerme instalarlas, como mucho una vez por semana"),
            Opt("update-check-quiet", &["config", "update_check", "quiet"], "only tell me", "solo avisarme"),
            Opt("update-check-off", &["config", "update_check", "off"], "don't look for them", "no buscarlas"),
        ]),
        Setting("Anonymous count", "Conteo anónimo", &[
            Opt("telemetry-on", &["config", "telemetry", "on"], "count my installs and weekly use", "contar mis instalaciones y el uso semanal"),
            Opt("telemetry-off", &["config", "telemetry", "off"], "send nothing", "no enviar nada"),
        ]),
    ]),
];

/// Every option as (id, its text in English, in Spanish), in the window's order.
#[cfg(test)]
pub(crate) fn options() -> Vec<(&'static str, &'static str, &'static str)> {
    TABS.iter().flat_map(|t| t.3.iter()).flat_map(|s| s.2.iter()).map(|o| (o.0, o.2, o.3)).collect()
}

/// The reviewers the review tab offers, as (reviewer, model, its text), in its order:
/// the installer asks with the same words.
pub(crate) fn reviewers() -> Vec<(&'static str, &'static str, &'static str)> {
    TABS.iter().flat_map(|t| t.3.iter()).flat_map(|s| s.2.iter())
        .filter(|o| o.0.starts_with("reviewer-") && o.1.len() == 4)
        .map(|o| (o.1[2], o.1[3], tr(o.2, o.3)))
        .collect()
}

/// Every option's id: a key or a herdr binding for one, from before they left the
/// palette, opens the settings window instead.
pub(crate) fn ids() -> impl Iterator<Item = &'static str> {
    TABS.iter().flat_map(|t| t.3.iter()).flat_map(|s| s.2.iter()).map(|o| o.0)
}

/// Every option's id, for the palette, which doesn't list them.
pub(crate) fn owns(id: &str) -> bool {
    ids().any(|o| o == id)
}

/// What one tab shows, in order: a setting's heading, then its options (indexes into the entries).
enum Line {
    Heading(String),
    Note(String),
    Blank,
    Option(usize),
}

/// Every option, marked as in effect, and each tab's lines.
struct View {
    entries: Vec<Entry>,
    tabs: Vec<Vec<Line>>,
}

/// Where an option goes: its tab and its setting.
fn place(id: &str) -> Option<(usize, usize)> {
    TABS.iter().enumerate().find_map(|(t, tab)| {
        tab.3.iter().position(|s| s.2.iter().any(|o| o.0 == id)).map(|s| (t, s))
    })
}

fn load() -> View {
    let mut entries: Vec<Entry> = TABS.iter().flat_map(|t| t.3.iter()).flat_map(|s| s.2.iter())
        .map(|o| shortcuts::setting_entry(o.0, tr(o.2, o.3), o.1.iter().map(|a| a.to_string()).collect()))
        .collect();
    shortcuts::mark_settings(&mut entries);
    mark_the_rest(&mut entries, &env::config());
    // Each option by its id; one the marking added (a custom mix as a profile) goes with
    // the option after it.
    let mut places = vec![(0, 0); entries.len()];
    let mut next = (0, 0);
    for (i, e) in entries.iter().enumerate().rev() {
        if let Some(p) = place(e.bare_id()) {
            next = p;
        }
        places[i] = next;
    }
    let tabs = TABS.iter().enumerate().map(|(t, tab)| {
        let mut lines = Vec::new();
        for (s, setting) in tab.3.iter().enumerate() {
            let of: Vec<usize> = (0..entries.len()).filter(|&i| places[i] == (t, s)).collect();
            if of.is_empty() {
                continue;
            }
            if !lines.is_empty() {
                lines.push(Line::Blank);
            }
            lines.push(Line::Heading(tr(setting.0, setting.1).to_string()));
            lines.extend(note(setting.0).iter().map(|(en, es)| Line::Note(tr(en, es).to_string())));
            lines.extend(of.into_iter().map(Line::Option));
        }
        lines
    }).collect();
    View { entries, tabs }
}

/// The settings the palette never marked: each by its value, or the default it has.
fn mark_the_rest(entries: &mut [Entry], cfg: &Value) {
    let value = |key: &str| cfg.get(key).str().map(str::trim).filter(|v| !v.is_empty()).map(String::from);
    let on = |key: &str| if value(key).as_deref() == Some("off") { "off" } else { "on" };
    for e in entries.iter_mut().filter(|e| e.current().is_empty()) {
        let Some(args) = e.args() else { continue };
        let now = match args {
            [c, key, _] if c == "config" && key == "start" => value("start"),
            [c, key, _] if c == "config" && matches!(key.as_str(), "terminal_tab" | "checkpoints") => Some(on(key).to_string()),
            [c, key, _] if c == "config" && key == "update_check" => Some(value(key).filter(|v| v == "quiet" || v == "off").unwrap_or_else(|| "on".into())),
            [c, key, _] if c == "config" && key == "telemetry" => Some(if crate::install::telemetry_off() { "off" } else { "on" }.to_string()),
            [c, key, _] if c == "config" && key == "plot_size" => {
                let size = value("plot_size").and_then(|v| crate::mirador::plot_size(&v)).unwrap_or(None);
                Some(crate::mirador::plot_size_text(size))
            }
            [c, key, _] if c == "config" && key == "theme" => Some(crate::theme::own_theme().unwrap_or("herdr").to_string()),
            [c, key, _] if c == "config" && key == "language" => Some(crate::i18n::resolve().to_string()),
            _ => None,
        };
        // Only what has a value to compare: a profile is marked by the palette's own rules.
        if now.is_some() && now.as_deref() == args.get(2).map(String::as_str) {
            e.set_current("●");
        }
    }
}

// ----------------------------------------------------------------------- the window

/// The first option at or after `from` (going down) or before it (going up).
fn option_near(lines: &[Line], from: usize, down: bool) -> Option<usize> {
    let is_option = |i: &usize| matches!(lines.get(*i), Some(Line::Option(_)));
    if down { (from..lines.len()).find(is_option) } else { (0..=from.min(lines.len().saturating_sub(1))).rev().find(is_option) }
}

/// "✓", "✓ active" or "✓ global", as herdr marks the one in use.
fn tick(current: &str) -> String {
    current.replacen('●', "✓", 1)
}

#[allow(clippy::too_many_arguments)]
fn draw(scr: &Screen, c: &Colors, view: &View, tab: usize, sel: usize, top: &mut usize, message: &str, read_only: bool) {
    let (cols, height) = scr.size();
    let mut f = String::from("\x1b[H\x1b[2J");
    f += &format!("\x1b[1;3H{BOLD}{}{}{RESET}", c.text, tr("settings", "ajustes"));
    // The tabs, the one in view highlighted.
    let mut x = 2;
    for (t, name) in TABS.iter().map(|t| tr(t.1, t.2)).enumerate() {
        let label = format!(" {name} ");
        if t == tab {
            f += &format!("\x1b[2;{x}H{}{}{BOLD}{label}{RESET}", c.sel_bg, c.accent);
        } else {
            f += &format!("\x1b[2;{x}H{}{label}{RESET}", c.muted);
        }
        x += crate::term::width(&label) + 2;
    }
    f += &format!("\x1b[3;1H{}{}{RESET}", c.dim, "─".repeat(cols));
    let lines = &view.tabs[tab];
    let rows = height.saturating_sub(8).max(1);
    if sel < *top {
        // A setting's heading (and its note) stays in view above its first option.
        *top = (0..sel).rev().take_while(|&i| !matches!(lines[i], Line::Option(_) | Line::Blank)).last().unwrap_or(sel);
    } else if sel >= *top + rows {
        *top = sel + 1 - rows;
    }
    for (n, line) in lines.iter().enumerate().skip(*top).take(rows) {
        let y = 5 + n - *top;
        match line {
            Line::Heading(h) => f += &format!("\x1b[{y};3H{BOLD}{}{}{RESET}", c.muted, clip(h, cols.saturating_sub(4))),
            Line::Note(t) => f += &format!("\x1b[{y};3H{}{}{RESET}", c.dim, clip(t, cols.saturating_sub(4))),
            Line::Blank => {}
            Line::Option(i) => {
                let e = &view.entries[*i];
                // The tick after the text, never cut by it.
                let mark = if e.current().is_empty() { String::new() } else { format!(" {}", tick(e.current())) };
                let text = format!("{}{mark}", clip(e.desc(), cols.saturating_sub(8 + crate::term::width(&mark))));
                if n == sel {
                    f += &format!("\x1b[{y};1H{}\x1b[2K {}▸{RESET}{}  {}{text}\x1b[K{RESET}", c.sel_bg, c.accent, c.sel_bg, c.text);
                } else {
                    f += &format!("\x1b[{y};5H{}{text}{RESET}", c.text);
                }
            }
        }
    }
    if !message.is_empty() {
        f += &format!("\x1b[{};3H{}{}{RESET}", height.saturating_sub(2), c.accent, clip(message, cols.saturating_sub(4)));
    }
    let hint = tr("↑↓ select   ←→ tab section", "↑↓ elegir   ←→ tab sección");
    f += &format!("\x1b[{};3H{}{}{RESET}", height.saturating_sub(1), c.dim, clip(hint, cols.saturating_sub(4)));
    let apply = if read_only { String::new() } else { format!(" ↲ {} ", tr("apply", "aplicar")) };
    let close = format!(" esc {} ", tr("close", "cerrar"));
    let w = crate::term::width(&apply) + crate::term::width(&close) + 2;
    let at = (cols.saturating_sub(w) / 2).max(1);
    f += &format!("\x1b[{height};{at}H{}{}{BOLD}{apply}{RESET}  {}{close}{RESET}", c.sel_bg, c.accent, c.muted);
    out(&f);
}

/// This program, by its path: `console::program()` quotes it for a shell.
fn me() -> std::path::PathBuf {
    std::env::current_exe().unwrap_or_else(|_| "corral".into())
}

/// Run what applies an option, as `corral …`: what it says, or why it couldn't.
fn apply(args: &[String]) -> Result<String, String> {
    let output = Command::new(me()).args(args)
        .stdin(Stdio::inherit()).stdout(Stdio::piped()).stderr(Stdio::piped()).output()
        .map_err(|e| trf!("couldn't run corral: {e}", "no pude ejecutar corral: {e}"))?;
    let said = |b: &[u8]| String::from_utf8_lossy(b).lines().map(str::trim).rfind(|l| !l.is_empty()).unwrap_or("").to_string();
    if output.status.success() {
        Ok(said(&output.stdout))
    } else {
        let e = said(&output.stderr);
        Err(e.strip_prefix("corral: ").unwrap_or(&e).to_string())
    }
}

/// The window, open on `tab` (its name on the command line).
pub fn popup(tab: Option<&str>) -> Result<(), String> {
    let Some(scr) = Screen::enter(false) else { return Err(tr("not a terminal", "no hay una terminal").into()) };
    let mut c = Colors::load();
    // Opened where an agent runs its commands, it shows the settings but changes nothing:
    // only you change them, from the palette or your own terminal. herdr's popup can't
    // tell who opened it, so the command that opened it says (run).
    let read_only = !crate::theme::by_the_user() || std::env::var_os("CORRAL_SETTINGS_READ_ONLY").is_some_and(|v| v == "1");
    let mut view = load();
    let mut tab = tab.and_then(|n| TABS.iter().position(|t| t.0 == n)).unwrap_or(0);
    let first = |view: &View, tab: usize| option_near(&view.tabs[tab], 0, true).unwrap_or(0);
    let mut sel = first(&view, tab);
    let mut top = 0;
    let mut message = if read_only {
        tr("Only you change these: open Settings from the palette (ctrl+b space)", "Solo tú cambias esto: abre Ajustes desde la paleta (ctrl+b space)").to_string()
    } else {
        String::new()
    };
    let mut size = (0, 0);
    let mut dirty = true;
    loop {
        if c.changed() {
            c = Colors::load();
            dirty = true;
        }
        if dirty || scr.size() != size {
            size = scr.size();
            draw(&scr, &c, &view, tab, sel, &mut top, &message, read_only);
            dirty = false;
        }
        let Some(k) = scr.key(500) else { continue };
        dirty = true;
        let lines = &view.tabs[tab];
        match k.as_str() {
            "quit" | "esc" | "q" => return Ok(()),
            "up" => sel = option_near(lines, sel.saturating_sub(1), false).unwrap_or(sel),
            "down" => sel = option_near(lines, sel + 1, true).unwrap_or(sel),
            "home" => sel = first(&view, tab),
            "end" => sel = option_near(lines, lines.len().saturating_sub(1), false).unwrap_or(sel),
            "right" | "\t" | "left" | "backtab" => {
                let back = matches!(k.as_str(), "left" | "backtab");
                tab = if back { (tab + TABS.len() - 1) % TABS.len() } else { (tab + 1) % TABS.len() };
                (sel, top) = (first(&view, tab), 0);
                if !read_only {
                    message.clear();
                }
            }
            "enter" if !read_only => {
                let Some(Line::Option(i)) = lines.get(sel) else { continue };
                let e = &view.entries[*i];
                // Even the one ticked: what is in effect isn't always what is saved (auto's
                // reviewer, a profile inherited from a folder above, DO_NOT_TRACK), and Enter saves it.
                let Some(args) = e.args().map(<[String]>::to_vec) else { continue };
                match apply(&args) {
                    Ok(said) => {
                        // Another language: the window again, in it, on the same tab.
                        if args.get(1).map(String::as_str) == Some("language") {
                            drop(scr);
                            return reopen(TABS[tab].0);
                        }
                        message = said;
                        let id = e.bare_id().to_string();
                        view = load();
                        // The same option, where the list moved it.
                        let lines = &view.tabs[tab];
                        sel = lines.iter().position(|l| matches!(l, Line::Option(j) if view.entries[*j].bare_id() == id))
                            .unwrap_or_else(|| first(&view, tab));
                    }
                    Err(e) => message = e,
                }
            }
            _ => dirty = false,
        }
    }
}

/// The window again, as a new program, so it reads the language just chosen.
fn reopen(tab: &str) -> Result<(), String> {
    use std::os::unix::process::CommandExt;
    let e = Command::new(me()).args(["_settings", tab]).exec();
    Err(trf!("couldn't open the settings again: {e}", "no pude abrir los ajustes otra vez: {e}"))
}

// ----------------------------------------------------------------------- the command

fn usage() -> String {
    let names: Vec<&str> = TABS.iter().map(|t| t.0).collect();
    trf!("usage: corral settings [{}] [--json]\n(corral config KEY VALUE changes one from a script)",
         "uso: corral settings [{}] [--json]\n(corral config CLAVE VALOR cambia uno desde un script)", names.join(" | "))
}

/// Every option, for `--json`: its tab, its setting, its text, what applies it and
/// whether it is in effect ("active", "global" or false, as `corral keys --json` said).
fn to_json(view: &View) -> Value {
    let mut out = Vec::new();
    for (t, lines) in view.tabs.iter().enumerate() {
        let mut heading = String::new();
        for line in lines {
            match line {
                Line::Heading(h) => heading = h.clone(),
                Line::Note(_) | Line::Blank => {}
                Line::Option(i) => {
                    let e = &view.entries[*i];
                    out.push(obj(vec![
                        ("tab", TABS[t].0.into()),
                        ("setting", heading.as_str().into()),
                        ("id", format!("setting:{}", e.bare_id()).into()),
                        ("description", e.desc().into()),
                        ("command", e.args().map(|a| Value::from(format!("corral {}", a.join(" ")))).unwrap_or(Value::Null)),
                        ("in_effect", shortcuts::in_effect(e.current())),
                    ]));
                }
            }
        }
    }
    Value::Arr(out)
}

/// Without a terminal: each tab, its settings and their options, with the one in effect
/// marked and the command that applies each.
fn print_list(view: &View) {
    for (t, lines) in view.tabs.iter().enumerate() {
        println!("{}{}", if t == 0 { "" } else { "\n" }, tr(TABS[t].1, TABS[t].2));
        for line in lines {
            match line {
                Line::Heading(h) => println!("  {h}"),
                Line::Note(t) => println!("  {t}"),
                Line::Blank => {}
                Line::Option(i) => {
                    let e = &view.entries[*i];
                    let mark = if e.current().is_empty() { "  ".to_string() } else { format!("{} ", tick(e.current())) };
                    let cmd = e.args().map(|a| format!("  (corral {})", a.join(" "))).unwrap_or_default();
                    println!("    {mark}{}{cmd}", e.desc());
                }
            }
        }
    }
}

/// `corral settings [TAB] [--json]`; `corral _settings [TAB]` is the window itself.
pub fn run(args: &[String], window: bool) -> Result<(), String> {
    if env::wants_help(args) {
        println!("{}", usage());
        return Ok(());
    }
    let json = args.iter().any(|a| a == "--json");
    let names: Vec<&String> = args.iter().filter(|a| !a.starts_with("--")).collect();
    if names.len() > 1 || args.iter().any(|a| a.starts_with("--") && a != "--json") {
        return Err(usage());
    }
    let tab = names.first().map(|n| n.as_str());
    if let Some(n) = tab {
        if !TABS.iter().any(|t| t.0 == n) {
            return Err(usage());
        }
    }
    if window {
        // From the palette, the tab comes in CORRAL_SETTINGS_TAB (herdr's popup takes no arguments).
        let asked = std::env::var("CORRAL_SETTINGS_TAB").ok();
        return popup(tab.or(asked.as_deref()));
    }
    if json {
        println!("{}", to_json(&load()).to_json_pretty(1));
        return Ok(());
    }
    if env::in_herdr() || std::env::var_os("HERDR_SOCKET_PATH").is_some() {
        let mut env_vars: Vec<(&str, &str)> = tab.map(|t| vec![("CORRAL_SETTINGS_TAB", t)]).unwrap_or_default();
        // herdr starts its popup as the plugin's, which reads as you: an agent's stays read-only.
        if !crate::theme::by_the_user() {
            env_vars.push(("CORRAL_SETTINGS_READ_ONLY", "1"));
        }
        if crate::vars::open_popup("settings", &env_vars).is_ok() {
            return Ok(());
        }
    }
    use std::io::IsTerminal;
    if std::io::stdout().is_terminal() && std::io::stdin().is_terminal() {
        return popup(tab);
    }
    print_list(&load());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every option has a place, the ids are unique, and each runs `corral config` or
    /// `corral profile`, what an agent's change waits for your yes in.
    #[test]
    fn each_option_is_a_setting_once() {
        let ids: Vec<&str> = TABS.iter().flat_map(|t| t.3.iter()).flat_map(|s| s.2.iter()).map(|o| o.0).collect();
        let mut sorted = ids.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted.len(), ids.len(), "an id twice");
        for o in TABS.iter().flat_map(|t| t.3.iter()).flat_map(|s| s.2.iter()) {
            assert!(matches!(o.1.first(), Some(&("config" | "profile"))), "{}", o.0);
            assert!(place(o.0).is_some() && owns(o.0));
        }
        assert!(!owns("layout") && !owns("verify"));
    }

    /// Each reviewer option sets the reviewer and the model its id names, so a model never
    /// goes to the other reviewer.
    #[test]
    fn each_reviewer_option_names_its_model() {
        let opts: Vec<&Opt> = TABS.iter().flat_map(|t| t.3.iter()).flat_map(|s| s.2.iter()).filter(|o| o.0.starts_with("reviewer-")).collect();
        assert_eq!(opts.len(), 8);
        for o in opts {
            let rest = o.0.strip_prefix("reviewer-").unwrap();
            let (tool, model) = rest.split_once('-').unwrap_or((rest, "default"));
            assert_eq!(o.1, ["config", "review_agent", tool, model], "{}", o.0);
        }
    }

    /// What the palette never marked is marked here, by its value or its default.
    #[test]
    fn the_settings_the_palette_never_marked_are_marked() {
        let marked = |cfg: &str| -> Vec<String> {
            let cfg = crate::json::parse(cfg).unwrap();
            let mut list: Vec<Entry> = ["start-r", "start-python", "terminal-tab-on", "terminal-tab-off", "checkpoints-on", "checkpoints-off",
                                        "plot-size-window", "plot-size-1000", "update-check-on", "update-check-quiet", "update-check-off"].iter()
                .map(|id| {
                    let o = TABS.iter().flat_map(|t| t.3.iter()).flat_map(|s| s.2.iter()).find(|o| o.0 == *id).unwrap();
                    shortcuts::setting_entry(o.0, o.2, o.1.iter().map(|a| a.to_string()).collect())
                })
                .collect();
            mark_the_rest(&mut list, &cfg);
            list.iter().filter(|e| !e.current().is_empty()).map(|e| e.bare_id().to_string()).collect()
        };
        // Unset: the defaults; start follows the project, so neither is marked.
        assert_eq!(marked("{}"), ["terminal-tab-on", "checkpoints-on", "plot-size-window", "update-check-on"]);
        assert_eq!(marked(r#"{"start":"python","terminal_tab":"off","checkpoints":"off","plot_size":"1000x650","update_check":"off"}"#),
                   ["start-python", "terminal-tab-off", "checkpoints-off", "plot-size-1000", "update-check-off"]);
        // New versions have three values: quiet tells without the offer's popup.
        assert_eq!(marked(r#"{"update_check":"quiet"}"#), ["terminal-tab-on", "checkpoints-on", "plot-size-window", "update-check-quiet"]);
        // What has no value of its own to compare (a profile) is left to the palette's marks.
        let mut profiles: Vec<Entry> = ["profile-open", "profile-sensitive", "profile-project-clear"].iter()
            .map(|id| shortcuts::setting_entry(id, id, vec!["profile".into(), id.trim_start_matches("profile-").into()]))
            .collect();
        mark_the_rest(&mut profiles, &crate::json::parse("{}").unwrap());
        assert!(profiles.iter().all(|e| e.current().is_empty()));
    }

    /// The arrows skip the headings.
    #[test]
    fn the_arrows_land_on_options() {
        let lines = vec![Line::Heading("a".into()), Line::Option(0), Line::Option(1), Line::Heading("b".into()), Line::Option(2)];
        assert_eq!(option_near(&lines, 0, true), Some(1));
        assert_eq!(option_near(&lines, 3, true), Some(4));
        assert_eq!(option_near(&lines, 3, false), Some(2));
        assert_eq!(option_near(&lines, 0, false), None);
        assert_eq!(tick("● active"), "✓ active");
    }
}
