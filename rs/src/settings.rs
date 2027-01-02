//! `corral settings` (Settings, in the palette): Corral's settings in a window with
//! tabs, the way herdr shows its own: ←→ or Tab change the tab, ↑↓ choose, Enter
//! applies, Esc closes. The palette keeps the actions; what stays set lives here.
//!
//! Each option runs what `corral config` or `corral profile` runs, so what an agent
//! changes still waits for your yes, and the window marks what is in effect as the
//! palette did: the console's stricter rules too, "active" and "global".
//!
//! The review tab lists the reviewers installed; Enter on one opens a menu of its models,
//! as it offers them (`agy models`, Claude Code's aliases), with a line to type any other.

use crate::env;
use crate::i18n::tr;
use crate::json::{obj, Value};
use crate::shortcuts::{self, Entry};
use crate::term::{clip, out, Screen};
use crate::vars::Colors;
use std::process::{Command, Stdio};
use std::sync::mpsc;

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
            ("Those installed here: Enter on one lists the models it offers.", "Los instalados aquí: Enter en uno muestra los modelos que ofrece."),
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
            Opt("agent-agy", &["config", "agent", "agy"], "Antigravity", "Antigravity"),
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
        // The providers installed; Enter on one opens the menu of its models (Models).
        Setting("Who reviews, and with which model", "Quién revisa, y con qué modelo", &[
            Opt("reviewer-claude", &["config", "review_agent", "claude"], "Claude Code (Anthropic's models)", "Claude Code (modelos de Anthropic)"),
            Opt("reviewer-agy", &["config", "review_agent", "agy"], "Antigravity (Google's models, and others it offers)",
                "Antigravity (modelos de Google, y otros que ofrezca)"),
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
            Opt("theme-graphite", &["config", "theme", "graphite"], "Graphite (near black, neutral grays)", "Grafito (casi negro, grises neutros)"),
            Opt("theme-ink", &["config", "theme", "ink"], "Ink (blue-black, soft colors)", "Tinta (negro azulado, colores suaves)"),
            Opt("theme-moonlight", &["config", "theme", "moonlight"], "Moonlight II (night blue, bright colors)", "Moonlight II (azul noche, colores vivos)"),
            Opt("theme-nvim-dark", &["config", "theme", "nvim-dark"], "Nvim Dark (Neovim's, pastel colors)", "Nvim Dark (el de Neovim, colores pastel)"),
            Opt("theme-spacegray", &["config", "theme", "spacegray"], "SpaceGray (blue-gray, muted colors)", "SpaceGray (gris azulado, colores apagados)"),
            Opt("theme-banana-blueberry", &["config", "theme", "banana-blueberry"], "Banana Blueberry (dark purple, bright colors)",
                "Banana Blueberry (morado oscuro, colores vivos)"),
            Opt("theme-amethyst", &["config", "theme", "amethyst"], "Amethyst (neutral grays, pastel colors, violet accent)",
                "Amatista (grises neutros, colores pastel, acento violeta)"),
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

/// The reviewers the review tab offers, as (reviewer, model, its text), in its order, each
/// with its default model: the installer asks with the same words, and the model is
/// chosen in the window, from what the reviewer offers.
pub(crate) fn reviewers() -> Vec<(&'static str, &'static str, &'static str)> {
    TABS.iter().flat_map(|t| t.3.iter()).flat_map(|s| s.2.iter())
        .filter(|o| o.0.starts_with("reviewer-") && o.1.len() == 3)
        .map(|o| (o.1[2], "default", tr(o.2, o.3)))
        .collect()
}

/// Every option's id: a key or a herdr binding for one, from before they left the
/// palette, opens the settings window instead.
pub(crate) fn ids() -> impl Iterator<Item = &'static str> {
    TABS.iter().flat_map(|t| t.3.iter()).flat_map(|s| s.2.iter()).map(|o| o.0)
}

/// Every option's id, for the palette, which doesn't list them: the reviewer-and-model
/// ones of 0.4.2 to 0.4.4 (reviewer-claude-opus…) too, so a key saved for one opens the window.
pub(crate) fn owns(id: &str) -> bool {
    ids().any(|o| o == id) || id.starts_with("reviewer-")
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

/// Where an option goes: its tab and its setting (a command of yours as reviewer, with the reviewers).
fn place(id: &str) -> Option<(usize, usize)> {
    let id = if id == "reviewer-other" { "reviewer-claude" } else { id };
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

// ------------------------------------------------------------- a reviewer's models

/// One line of a reviewer's menu.
#[derive(Clone, Debug, PartialEq)]
enum Item {
    /// Its default model (`review_model` unset).
    Default,
    /// A model it offers, or the one you chose that it doesn't list: (name, how it shows).
    Model(String, String),
    /// Type any other.
    Type,
}

/// The menu Enter on a reviewer opens: its default first, the model you chose for it if
/// it doesn't list that one, then the models it offers (crate::review::offered_models:
/// agy's list, Claude Code's aliases), and a line to type any other. The list from the
/// last time shows at once, and is asked for again while the menu is open; with the
/// sensitive profile agy isn't asked (it reaches Google), only the list from before shows.
struct Models {
    tool: &'static str,
    offered: crate::review::Models,
    /// Still asking, with nothing from before to show.
    loading: bool,
    /// Not asked, for the sensitive profile keeps Corral from connecting.
    kept_local: bool,
    asking: Option<mpsc::Receiver<Option<crate::review::Models>>>,
    /// Whether this reviewer is the one in effect, and the model saved for it (None: its default).
    chosen: bool,
    saved: Option<String>,
    sel: usize,
    top: usize,
    /// The model being typed, after Enter on Type.
    typing: Option<String>,
}

impl Models {
    fn open(tool: &'static str) -> Models {
        // agy asks Google for its list; Claude Code's help reaches nothing.
        let kept_local = tool == "agy" && crate::profile::local_only(std::env::current_dir().ok().as_deref());
        let asking = (!kept_local).then(|| {
            let (tx, rx) = mpsc::channel();
            std::thread::spawn(move || {
                let _ = tx.send(crate::review::offered_models(tool));
            });
            rx
        });
        let offered = crate::review::cached_models(tool).unwrap_or_default();
        let (chosen, saved) = in_effect_for(tool, &env::config(), |p| env::which(p).is_some());
        let loading = offered.is_empty() && asking.is_some();
        let mut m = Models { tool, loading, kept_local, offered, asking, chosen, saved, sel: 0, top: 0, typing: None };
        // On the one in effect.
        m.sel = m.items().iter().position(|i| m.ticked(i)).unwrap_or(0);
        m
    }

    fn items(&self) -> Vec<Item> {
        let mut out = vec![Item::Default];
        if let Some(m) = self.saved.as_ref().filter(|m| self.chosen && !self.offered.iter().any(|(id, _)| id == *m)) {
            out.push(Item::Model(m.clone(), m.clone()));
        }
        out.extend(self.offered.iter().map(|(id, shown)| Item::Model(id.clone(), shown.clone())));
        out.push(Item::Type);
        out
    }

    fn ticked(&self, item: &Item) -> bool {
        self.chosen && match item {
            Item::Default => self.saved.is_none(),
            Item::Model(id, _) => self.saved.as_deref() == Some(id.as_str()),
            Item::Type => false,
        }
    }

    /// The fresh list, when it came: true when the menu changed. The selection stays on
    /// the same line.
    fn poll(&mut self) -> bool {
        let Some(rx) = &self.asking else { return false };
        let fresh = match rx.try_recv() {
            Ok(list) => list,
            Err(mpsc::TryRecvError::Empty) => return false,
            Err(mpsc::TryRecvError::Disconnected) => None,
        };
        self.asking = None;
        self.loading = false;
        if let Some(list) = fresh.filter(|l| *l != self.offered) {
            let at = self.items().get(self.sel).cloned();
            crate::review::remember_models(self.tool, &list);
            self.offered = list;
            let items = self.items();
            self.sel = at.and_then(|a| items.iter().position(|i| match (i, &a) {
                (Item::Model(x, _), Item::Model(y, _)) => x == y,
                _ => *i == a,
            })).unwrap_or(0);
        }
        true
    }

    fn heading(&self) -> String {
        match self.tool {
            "agy" => tr("Antigravity: which model", "Antigravity: qué modelo").into(),
            _ => tr("Claude Code: which model", "Claude Code: qué modelo").into(),
        }
    }

    fn note(&self) -> String {
        match (self.tool, self.loading, self.offered.is_empty()) {
            ("agy", _, true) if self.kept_local => tr("With the sensitive profile Corral doesn't ask agy: type a model's name (agy models lists them).",
                                                     "Con el perfil sensible Corral no le pregunta a agy: escribe el nombre de un modelo (agy models los lista).").into(),
            ("agy", _, false) if self.kept_local => tr("The models agy offered the last time: with the sensitive profile Corral doesn't ask it.",
                                                      "Los modelos que ofreció agy la última vez: con el perfil sensible Corral no le pregunta.").into(),
            ("agy", true, _) => tr("Asking agy which models it offers…", "Preguntándole a agy qué modelos ofrece…").into(),
            ("agy", false, true) => tr("agy didn't list its models: type one's name (agy models lists them).",
                                      "agy no listó sus modelos: escribe el nombre de uno (agy models los lista).").into(),
            ("agy", false, false) => tr("The models your agy offers now (agy models).", "Los modelos que ofrece tu agy ahora (agy models).").into(),
            (_, false, true) => tr("Claude Code lists no models: type an alias or a model's full name.",
                                   "Claude Code no lista sus modelos: escribe un alias o el nombre completo de un modelo.").into(),
            _ => tr("Claude Code's aliases, each its latest model; or type a full name.",
                    "Los alias de Claude Code, cada uno su último modelo; o escribe un nombre completo.").into(),
        }
    }

    fn label(&self, item: &Item) -> String {
        match item {
            Item::Default if self.tool == "agy" => trf!("the default, {}", "el predeterminado, {}", crate::review::AGY_MODEL),
            Item::Default => tr("its default model, the one your Claude Code uses", "su modelo por defecto, el que usa tu Claude Code").into(),
            Item::Model(id, shown) if shown == id => id.clone(),
            Item::Model(id, shown) => format!("{shown} · {id}"),
            Item::Type => tr("another model: type its name", "otro modelo: escribe su nombre").into(),
        }
    }

    /// What applies a model: `corral config review_agent TOOL MODEL`.
    fn args(&self, model: &str) -> Vec<String> {
        ["config", "review_agent", self.tool, model].iter().map(|a| a.to_string()).collect()
    }
}

/// Whether `tool` is the reviewer in effect, and the model saved for it (None: its default),
/// as crate::review::Reviewer reads them: a model belongs to the reviewer you named.
fn in_effect_for(tool: &str, cfg: &Value, installed: impl Fn(&str) -> bool) -> (bool, Option<String>) {
    let now = crate::review::Reviewer::from_config(cfg, installed);
    let named = matches!(cfg.get("review_agent").str().map(str::trim), Some(c) if !c.is_empty() && c != "auto");
    let saved = cfg.get("review_model").str().map(str::trim).filter(|m| named && !m.is_empty() && *m != "default").map(String::from);
    (now.name() == tool, saved)
}

/// A key typed into a model's name: the name as it is after it, None for a key that isn't text.
fn type_model(name: &str, key: &str) -> Option<String> {
    if key == "backspace" {
        let mut n = name.to_string();
        n.pop();
        return Some(n);
    }
    let mut chars = key.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if !c.is_control() && name.chars().count() < 100 => Some(format!("{name}{c}")),
        (Some(c), None) if !c.is_control() => Some(name.to_string()),
        _ => None,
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
fn draw(scr: &Screen, c: &Colors, view: &View, tab: usize, sel: usize, top: &mut usize, message: &str, read_only: bool, menu: Option<&mut Models>) {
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
    let rows = height.saturating_sub(8).max(1);
    if let Some(m) = menu {
        draw_models(&mut f, c, m, cols, height, rows, message);
        out(&f);
        return;
    }
    let lines = &view.tabs[tab];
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

/// A reviewer's menu in the window's body: its heading and note, its models, the one in
/// effect ticked, and the name being typed at the foot.
fn draw_models(f: &mut String, c: &Colors, m: &mut Models, cols: usize, height: usize, rows: usize, message: &str) {
    *f += &format!("\x1b[5;3H{BOLD}{}{}{RESET}", c.muted, clip(&m.heading(), cols.saturating_sub(4)));
    *f += &format!("\x1b[6;3H{}{}{RESET}", c.dim, clip(&m.note(), cols.saturating_sub(4)));
    let items = m.items();
    let rows = rows.saturating_sub(2).max(1);
    m.sel = m.sel.min(items.len().saturating_sub(1));
    if m.sel < m.top {
        m.top = m.sel;
    } else if m.sel >= m.top + rows {
        m.top = m.sel + 1 - rows;
    }
    for (n, item) in items.iter().enumerate().skip(m.top).take(rows) {
        let y = 7 + n - m.top;
        let mark = if m.ticked(item) { " ✓" } else { "" };
        let text = format!("{}{mark}", clip(&m.label(item), cols.saturating_sub(8 + crate::term::width(mark))));
        if n == m.sel {
            *f += &format!("\x1b[{y};1H{}\x1b[2K {}▸{RESET}{}  {}{text}\x1b[K{RESET}", c.sel_bg, c.accent, c.sel_bg, c.text);
        } else {
            *f += &format!("\x1b[{y};5H{}{text}{RESET}", c.text);
        }
    }
    let below = items.len().saturating_sub(m.top + rows);
    if below > 0 {
        *f += &format!("\x1b[{};5H{}{}{RESET}", 7 + rows, c.dim, trf!("↓ {below} more", "↓ {below} más"));
    }
    if let Some(name) = &m.typing {
        let ask = tr("Model: ", "Modelo: ");
        *f += &format!("\x1b[{};3H{}{BOLD}{ask}{RESET}{}{}{}▏{RESET}", height.saturating_sub(2), c.accent, c.text,
                       typed_tail(name, cols.saturating_sub(5 + crate::term::width(ask))), c.accent);
    } else if !message.is_empty() {
        *f += &format!("\x1b[{};3H{}{}{RESET}", height.saturating_sub(2), c.accent, clip(message, cols.saturating_sub(4)));
    }
    // While a name is typed, what went wrong with it shows below it, in place of the hint.
    match (&m.typing, message.is_empty()) {
        (Some(_), false) => *f += &format!("\x1b[{};3H{}{}{RESET}", height.saturating_sub(1), c.accent, clip(message, cols.saturating_sub(4))),
        _ => {
            let hint = if m.typing.is_some() { tr("the model's name, as the reviewer takes it", "el nombre del modelo, como lo recibe el revisor") }
                       else { tr("↑↓ select   ← back", "↑↓ elegir   ← volver") };
            *f += &format!("\x1b[{};3H{}{}{RESET}", height.saturating_sub(1), c.dim, clip(hint, cols.saturating_sub(4)));
        }
    }
    let choose = if m.typing.is_some() { format!(" ↲ {} ", tr("save", "guardar")) } else { format!(" ↲ {} ", tr("choose", "elegir")) };
    let back = format!(" esc {} ", tr("back", "volver"));
    let w = crate::term::width(&choose) + crate::term::width(&back) + 2;
    let at = (cols.saturating_sub(w) / 2).max(1);
    *f += &format!("\x1b[{height};{at}H{}{}{BOLD}{choose}{RESET}  {}{back}{RESET}", c.sel_bg, c.accent, c.muted);
}

/// The end of a name being typed that fits in `room` cells, the cursor's end: "…" stands
/// for what scrolled off to the left.
fn typed_tail(name: &str, room: usize) -> String {
    let n = name.chars().count();
    if n <= room {
        return name.to_string();
    }
    let keep = room.saturating_sub(1);
    format!("…{}", name.chars().skip(n - keep).collect::<String>())
}

/// What a key does in a reviewer's menu.
#[derive(Debug, PartialEq)]
enum MenuKey {
    /// Nothing to redraw.
    Ignored,
    /// The menu changed.
    Moved,
    /// Back to the tab.
    Close,
    /// Save this model (`default`: the reviewer's own).
    Apply(String),
    /// A name that no reviewer would take.
    Invalid,
}

fn menu_key(m: &mut Models, key: &str) -> MenuKey {
    if let Some(name) = m.typing.clone() {
        return match key {
            "esc" => {
                m.typing = None;
                MenuKey::Moved
            }
            "enter" => {
                let name = name.trim().to_string();
                if crate::review::model_name_ok(&name) { MenuKey::Apply(name) } else { MenuKey::Invalid }
            }
            _ => match type_model(&name, key) {
                Some(n) => {
                    m.typing = Some(n);
                    MenuKey::Moved
                }
                None => MenuKey::Ignored,
            },
        };
    }
    let last = m.items().len().saturating_sub(1);
    match key {
        "up" => m.sel = m.sel.saturating_sub(1),
        "down" => m.sel = (m.sel + 1).min(last),
        "home" => m.sel = 0,
        "end" => m.sel = last,
        "esc" | "left" | "backtab" | "q" => return MenuKey::Close,
        "enter" => {
            return match m.items().get(m.sel) {
                Some(Item::Default) => MenuKey::Apply("default".into()),
                Some(Item::Model(id, _)) => MenuKey::Apply(id.clone()),
                Some(Item::Type) => {
                    m.typing = Some(String::new());
                    MenuKey::Moved
                }
                None => MenuKey::Ignored,
            };
        }
        _ => return MenuKey::Ignored,
    }
    MenuKey::Moved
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
    // A reviewer's menu of models, while it is open.
    let mut menu: Option<Models> = None;
    loop {
        if c.changed() {
            c = Colors::load();
            dirty = true;
        }
        if menu.as_mut().is_some_and(Models::poll) {
            dirty = true;
        }
        if dirty || scr.size() != size {
            size = scr.size();
            draw(&scr, &c, &view, tab, sel, &mut top, &message, read_only, menu.as_mut());
            dirty = false;
        }
        // Often enough that the list shows as soon as the reviewer gives it.
        let Some(k) = scr.key(if menu.as_ref().is_some_and(|m| m.asking.is_some()) { 100 } else { 500 }) else { continue };
        dirty = true;
        if k == "quit" {
            return Ok(());
        }
        if let Some(m) = menu.as_mut() {
            match menu_key(m, &k) {
                MenuKey::Ignored => dirty = false,
                MenuKey::Moved => message.clear(),
                MenuKey::Close => {
                    menu = None;
                    message.clear();
                }
                MenuKey::Invalid => message = tr("A model's name has letters, digits and . _ - : / @ only",
                                                 "El nombre de un modelo tiene solo letras, dígitos y . _ - : / @").into(),
                MenuKey::Apply(model) => match apply(&m.args(&model)) {
                    Ok(said) => {
                        let id = format!("reviewer-{}", m.tool);
                        menu = None;
                        message = said;
                        view = load();
                        let lines = &view.tabs[tab];
                        sel = lines.iter().position(|l| matches!(l, Line::Option(j) if view.entries[*j].bare_id() == id))
                            .unwrap_or_else(|| first(&view, tab));
                    }
                    Err(e) => message = e,
                },
            }
            continue;
        }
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
                // A reviewer: the menu of its models, which applies it with the model chosen.
                match e.bare_id() {
                    "reviewer-claude" => { menu = Some(Models::open("claude")); message.clear(); continue; }
                    "reviewer-agy" => { menu = Some(Models::open("agy")); message.clear(); continue; }
                    _ => {}
                }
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

    /// The review tab names the providers, no model: each one's models come from it, in
    /// the menu Enter opens. A key saved for a reviewer-and-model option of before opens the window.
    #[test]
    fn the_reviewers_are_the_providers_and_their_models_a_menu() {
        let opts: Vec<&Opt> = TABS.iter().flat_map(|t| t.3.iter()).flat_map(|s| s.2.iter()).filter(|o| o.0.starts_with("reviewer-")).collect();
        let args: Vec<&[&str]> = opts.iter().map(|o| o.1).collect();
        assert_eq!(args, [&["config", "review_agent", "claude"][..], &["config", "review_agent", "agy"][..]]);
        assert_eq!(reviewers().iter().map(|r| (r.0, r.1)).collect::<Vec<_>>(), [("claude", "default"), ("agy", "default")]);
        assert!(owns("reviewer-claude-opus") && owns("reviewer-agy-gemini-4-neon-low"));
        assert_eq!(place("reviewer-other"), place("reviewer-claude"));
    }

    fn menu(tool: &'static str, offered: &[(&str, &str)], cfg: &str) -> Models {
        let (chosen, saved) = in_effect_for(tool, &crate::json::parse(cfg).unwrap(), |_| true);
        let offered = offered.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
        Models { tool, offered, loading: false, kept_local: false, asking: None, chosen, saved, sel: 0, top: 0, typing: None }
    }

    /// The menu: the default first, then what the reviewer offers, a model you chose that it
    /// doesn't list, and a line to type any other; the one in effect ticked, for the reviewer in effect only.
    #[test]
    fn a_reviewers_menu_lists_its_models_and_ticks_the_one_in_effect() {
        let agy = [("gemini-4-neon-high", "Gemini 4 Neon (High)"), ("gemini-4-carbon-high", "Gemini 4 Carbon (High)")];
        let m = menu("agy", &agy, r#"{"review_agent":"agy","review_model":"gemini-4-carbon-high"}"#);
        let items = m.items();
        assert_eq!(items.len(), 4);
        assert_eq!((&items[0], &items[3]), (&Item::Default, &Item::Type));
        let ticked: Vec<String> = items.iter().filter(|i| m.ticked(i)).map(|i| m.label(i)).collect();
        assert_eq!(ticked, ["Gemini 4 Carbon (High) · gemini-4-carbon-high"]);
        assert_eq!(m.args("gemini-4-carbon-high"), ["config", "review_agent", "agy", "gemini-4-carbon-high"]);
        // Its default, when no model is saved: agy's is Corral's choice, named.
        let m = menu("agy", &agy, r#"{"review_agent":"agy"}"#);
        assert!(m.ticked(&Item::Default) && m.label(&Item::Default).contains(crate::review::AGY_MODEL));
        // A model you typed that it doesn't list: right after the default, ticked.
        let m = menu("claude", &[("opus", "opus")], r#"{"review_agent":"claude","review_model":"claude-opus-5-5"}"#);
        assert_eq!(m.items()[1], Item::Model("claude-opus-5-5".into(), "claude-opus-5-5".into()));
        assert!(m.ticked(&m.items()[1]));
        // Another reviewer's menu ticks nothing, and keeps no model of the other's.
        let m = menu("claude", &[("opus", "opus")], r#"{"review_agent":"agy","review_model":"gemini-4-carbon-high"}"#);
        assert!(m.items().iter().all(|i| !m.ticked(i)) && m.items().len() == 3);
    }

    /// The keys of a reviewer's menu: Enter on a model applies it, on the last line it asks
    /// for a name, which applies when it is one a reviewer could take; Esc goes back.
    #[test]
    fn a_reviewers_menu_takes_a_model_or_a_typed_name() {
        let mut m = menu("agy", &[("gemini-4-carbon-high", "Gemini 4 Carbon (High)")], "{}");
        assert_eq!(menu_key(&mut m, "enter"), MenuKey::Apply("default".into()));
        assert_eq!(menu_key(&mut m, "down"), MenuKey::Moved);
        assert_eq!(menu_key(&mut m, "enter"), MenuKey::Apply("gemini-4-carbon-high".into()));
        assert_eq!(menu_key(&mut m, "end"), MenuKey::Moved);
        assert_eq!(menu_key(&mut m, "enter"), MenuKey::Moved);
        assert_eq!(m.typing.as_deref(), Some(""));
        for k in ["g", "e", "m", " ", "backspace", "x"] {
            menu_key(&mut m, k);
        }
        assert_eq!(m.typing.as_deref(), Some("gemx"));
        assert_eq!(menu_key(&mut m, "enter"), MenuKey::Apply("gemx".into()));
        m.typing = Some("two words".into());
        assert_eq!(menu_key(&mut m, "enter"), MenuKey::Invalid);
        assert_eq!(menu_key(&mut m, "esc"), MenuKey::Moved);
        assert!(m.typing.is_none());
        assert_eq!(menu_key(&mut m, "esc"), MenuKey::Close);
        // A long name shows its end, where it is typed.
        assert_eq!(typed_tail("gemini-4-carbon-high", 30), "gemini-4-carbon-high");
        assert_eq!(typed_tail("gemini-4-carbon-high", 8), "…on-high");
    }

    /// With the sensitive profile agy isn't asked: the list from before, or a line to type
    /// one, never a wait that doesn't end.
    #[test]
    fn with_the_sensitive_profile_the_menu_doesnt_ask_agy() {
        let mut m = menu("agy", &[], "{}");
        m.kept_local = true;
        assert!(m.note().contains("agy models") && !m.poll());
        assert_eq!(m.items(), [Item::Default, Item::Type]);
        let mut m = menu("agy", &[("gemini-4-carbon-high", "Gemini 4 Carbon (High)")], "{}");
        m.kept_local = true;
        assert!(m.note().contains(tr("the last time", "la última vez")), "{}", m.note());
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
