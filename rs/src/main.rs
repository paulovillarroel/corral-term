//! corral: Corral's command, all of it. It talks to herdr's socket directly
//! and has no dependencies beyond the C library.

#[macro_use]
mod i18n;
mod approve;
mod approved;
mod approved_job;
mod ark;
mod audit;
mod console;
mod contain;
mod context;
mod data_files;
mod database;
mod decisions;
mod deletes;
mod duckdb;
mod editor;
mod elsewhere;
mod env;
mod excel;
mod files;
mod gate;
mod eval;
mod herdr;
mod install;
mod jobs;
mod jobs_window;
mod json;
mod kept;
mod lasting;
mod lazygit;
mod layout;
mod lsp;
mod mirador;
mod news;
mod os;
mod otlp;
mod outside;
mod permissions;
mod plots;
mod problem;
mod profile;
mod proxy;
mod quarto;
mod queries;
mod risk;
mod send;
mod settings;
mod setup;
mod sha256;
mod shortcuts;
mod table;
mod term;
#[cfg(test)]
mod testdir;
mod theme;
mod toml;
mod vars;
mod review;
mod turn;
mod update_offer;
mod verify;
mod versions;
mod witness;
mod workspace;
mod zip;
mod zmtp;

use std::io::IsTerminal;

const HELP: &str = "corral: R and Python consoles, tables and plots next to your agents, in herdr.

Usage: corral                     opens the workspace here: in herdr, like ctrl+b a; elsewhere, herdr with it
       corral COMMAND [OPTIONS]   (corral COMMAND --help for its options)

Workspace
  layout       opens the workspace (ctrl+b a; --focus code, ctrl+b shift+s; --focus notebook)
  close        closes the layout, and the agent and terminal tab when idle (ctrl+b shift+q)
  toggle       expands the script (or the agent) or the console (ctrl+b t)
  switch       switches the console between R and Python (ctrl+b y)
  script       adds the editor, or reads, saves or writes the draft
  console      marks a pane as the R or Python console (ctrl+b m)
  versions     the R version (rig) or Python version (uv) the consoles run
  keys         the shortcut palette (ctrl+b space); --list, --json, --change
  lazygit      lazygit, if you installed it, in the folder of the pane you are in

Code and data
  send         sends code to the console (Ctrl+R, F5, ctrl+b enter)
  eval         runs code in your console and prints the result (for agents)
  run          runs a script, or code, in an R or Python of its own, apart from your console
  jobs         what runs apart: running, waiting and ended; show ID its output, stop ID stops it
  context      what your agent sees: consoles, SQL, its rules (--json for agents)
  profile      security profile for agents: open, balanced, standard, sensitive (--project for one folder, --forget)
  audit        what agents ran in your consoles (--last N, --json, --summary)
  vars         the variables (window, --json for agents, --split)
  view         opens a table (parquet, csv, xlsx…) or lists the project's, --mirador for the browser
  plots        the plots (ctrl+b f)
  mirador      Mirador, the view in your browser (--open, --files, --database, --url, --stop)
  open         opens a local link or an HTML file in the browser (--html: the editor's)
  preview      Quarto's preview of a document in the browser, updated when you save (--stop)
  render       the finished document, as Quarto writes it (--to pdf, docx…)
  verify       reruns a script from scratch in a copy of the project, with a receipt
  review       a second agent, with clean context, reviews a verified script's decisions
  approve      approves a script's results to go out: verified, or a corral run's (--job) (--status: whether it holds)
  decide       keeps what you decided about the analysis in the project's DECISIONS.md, for every review

Setup
  settings     the settings window: agents, security, who reviews, audit, layout, theme (ctrl+b space → Settings)
  config       reads or changes one setting from a script (language, agent, theme, R console…)
  theme        applies herdr's theme to the editor, the viewers and Mirador
  ark          Ark's status, or --install
  doctor       checks that everything is in order
  install      checks the requirements and repairs the installation (--check)
  update       installs the latest version (--check only says if there is one)
  news         what's new: the release notes since the version you had
  uninstall    removes Corral from herdr, R, the editor and your agents
";

const HELP_ES: &str = "corral: consolas de R y Python, tablas y gráficos junto a tus agentes, en herdr.

Uso: corral                     abre el espacio de trabajo aquí: en herdr, como ctrl+b a; afuera, herdr con él
     corral COMANDO [OPCIONES]   (corral COMANDO --help para sus opciones)

Espacio de trabajo
  layout       abre el espacio de trabajo (ctrl+b a; --focus code, ctrl+b shift+s; --focus notebook)
  close        cierra el layout, y el agente y la pestaña terminal si están libres (ctrl+b shift+q)
  toggle       expande el script (o el agente) o la consola (ctrl+b t)
  switch       la consola pasa a R o a Python (ctrl+b y)
  script       agrega el editor, o lee, guarda o escribe el borrador
  console      marca un panel como consola de R o Python (ctrl+b m)
  versions     la versión de R (rig) o de Python (uv) de las consolas
  keys         la paleta de atajos (ctrl+b space); --list, --json, --change
  lazygit      lazygit, si lo instalaste, en la carpeta del panel donde estás

Código y datos
  send         envía código a la consola (Ctrl+R, F5, ctrl+b enter)
  eval         ejecuta código en tu consola e imprime el resultado (para agentes)
  run          corre un script, o código, en un R o Python propio, aparte de tu consola
  jobs         lo que corre aparte: en curso, en espera y terminado; show ID su salida, stop ID lo detiene
  context      lo que ve tu agente: consolas, SQL, sus reglas (--json para agentes)
  profile      perfil de seguridad para agentes: open, balanced, standard, sensitive (--project para una carpeta, --forget)
  audit        lo que los agentes ejecutaron en tus consolas (--last N, --json, --summary)
  vars         las variables (ventana, --json para agentes, --split)
  view         abre una tabla (parquet, csv, xlsx…) o lista las del proyecto, --mirador para el navegador
  plots        los gráficos (ctrl+b f)
  mirador      Mirador, la vista en el navegador (--open, --files, --database, --url, --stop)
  open         abre un enlace local o un archivo HTML en el navegador (--html: el del editor)
  preview      la vista previa de Quarto de un documento en el navegador, al día cada vez que guardas (--stop)
  render       el documento terminado, como lo escribe Quarto (--to pdf, docx…)
  verify       vuelve a correr un script desde cero en una copia del proyecto, con un recibo
  review       un segundo agente, con contexto limpio, revisa las decisiones de un script verificado
  approve      aprueba que salgan los resultados de un script: verificado, o de un corral run (--job) (--status: si vale)
  decide       guarda lo que decidiste sobre el análisis en el DECISIONS.md del proyecto, para cada revisión

Instalación y ajustes
  settings     la ventana de ajustes: agentes, seguridad, quién revisa, auditoría, layout, tema (ctrl+b space → Ajustes)
  config       lee o cambia un ajuste desde un script (idioma, agente, tema, consola de R…)
  theme        aplica el tema de herdr al editor, los visores y Mirador
  ark          estado de Ark, o --install
  doctor       revisa que esté todo en orden
  install      revisa los requisitos y repara la instalación (--check)
  update       instala la última versión (--check solo dice si hay una)
  news         las novedades: las notas de las versiones desde la que tenías
  uninstall    quita Corral de herdr, R, el editor y tus agentes
";

/// `corral` alone, typed in a terminal: in a herdr pane it opens the workspace, as
/// ctrl+b a does (it runs `corral layout`, without the JSON that prints for
/// agents); in any other terminal, herdr opens with it. With no terminal (an
/// agent's command, a script), `corral` prints the help.
fn launch() -> Result<(), String> {
    if !env::in_herdr() {
        return workspace::launch_herdr();
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let status = std::process::Command::new(exe).arg("layout")
        .stdout(std::process::Stdio::null())
        .status()
        .map_err(|e| e.to_string())?;
    if !status.success() {
        // `corral layout` already said why on stderr.
        std::process::exit(status.code().unwrap_or(1));
    }
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let rest = args.get(1..).unwrap_or(&[]);
    env::keep_state_private(); // what agents ran, your history: yours only
    let result = match args.first().map(String::as_str) {
        Some("send") => send::run(rest, &args),
        Some("eval") => eval::run(rest),
        Some("run") => jobs::run(rest),
        Some("jobs") => jobs::jobs(rest),
        Some("_job") => jobs::watch(rest),
        Some("_jobs") => jobs_window::popup(),
        Some("_kept") => kept::run(rest),
        Some("_job-output") => jobs_window::pane(rest),
        Some("_approve") => approve::run(rest),
        Some("audit") => audit::run(rest, false),
        Some("_audit") => audit::run(rest, true),
        Some("_audit-forward") => audit::forward_now(rest),
        Some("_console") => console::run(rest),
        Some("_editor") => editor::run(rest),
        Some("keys") => shortcuts::run(rest, false),
        Some("_keys") => shortcuts::run(rest, true),
        Some("_press") => shortcuts::press(rest),
        Some("toggle") => layout::toggle(rest),
        Some("switch") => layout::switch(rest),
        Some("_lsp") => lsp::run(rest),
        Some("vars") => vars::run(rest, &args, false),
        Some("_vars") => vars::run(rest, &args, true),
        Some("_mirador") => mirador::serve(),
        Some("_table") => table::run(rest, &args),
        Some("theme") => theme::cmd_theme(rest),
        Some("layout") => workspace::layout(rest),
        Some("close") => workspace::close(rest),
        Some("script") => workspace::script(rest),
        Some("console") => workspace::mark_console(rest),
        Some("settings") => settings::run(rest, false),
        Some("_settings") => settings::run(rest, true),
        Some("versions") => versions::run(rest, false),
        Some("_versions") => versions::run(rest, true),
        Some("plots") => plots::cmd_plots(rest),
        Some("_plots") => plots::cmd_plots_tui(rest),
        Some("_plot-ready") => plots::cmd_plot_ready(rest),
        Some("context") => context::run(rest, false),
        Some("profile") => profile::cmd_profile(rest),
        Some("_context") => context::run(rest, true),
        Some("_keep-plots") => mirador::cmd_keep_plots(rest),
        Some("_show-object") => plots::cmd_show_object(rest),
        Some("view") => plots::cmd_view(rest),
        Some("_files") => data_files::popup(),
        Some("open") => plots::cmd_open(rest),
        Some("preview") => quarto::preview(rest),
        Some("_preview") => quarto::serve(rest),
        Some("render") => quarto::render(rest),
        Some("verify") => verify::run(rest),
        Some("approve") => approved::run(rest),
        Some("decide") => decisions::run(rest),
        Some("review") => review::run(rest),
        Some("_verify") => verify::popup(rest),
        Some("_review") => review::popup(rest),
        Some("_turn-review") => turn::run(rest),
        Some("_shell-check") => gate::run(rest),
        Some("_render") => quarto::render_popup(rest),
        Some("mirador") => plots::cmd_mirador(rest),
        Some("ark") => setup::cmd_ark(rest),
        Some("doctor") => setup::cmd_doctor(rest),
        Some("install") => install::cmd_install(rest),
        Some("uninstall") => install::cmd_uninstall(rest),
        Some("update") => install::cmd_update(rest, false),
        Some("_update") => install::cmd_update(rest, true),
        Some("_update-check") => install::cmd_update_check(),
        Some("_usage-count") => install::cmd_usage_count(),
        Some("news") => news::run(rest),
        Some("_news") => news::popup(),
        Some("_news-due") => news::run_due(rest),
        Some("_update-offer") => update_offer::popup(),
        Some("_update-offer-due") => update_offer::run_due(rest),
        Some("_problem") => problem::popup(),
        Some("lazygit") => lazygit::run(rest),
        Some("_lazygit") => lazygit::popup(),
        Some("config") => theme::cmd_config(rest),
        Some("--version" | "-V") => {
            println!("corral {} ({})", env!("CARGO_PKG_VERSION"), env::repo().display());
            Ok(())
        }
        None if std::io::stdin().is_terminal() && std::io::stdout().is_terminal() => launch(),
        None | Some("--help" | "-h" | "help") => {
            print!("{}", i18n::tr(HELP, HELP_ES));
            Ok(())
        }
        Some(other) => Err(trf!("unknown command '{other}'; corral --help lists them", "no conozco el comando '{other}'; corral --help muestra los que hay")),
    };
    env::keep_state_private(); // also when this command created it
    if let Err(e) = result {
        eprintln!("corral: {}", term::visible(&e, false).0); // it may quote a file's own names
        // Run by herdr for the plugin (the palette, a key), nobody reads that: a popup says it.
        problem::failed(&args, &e);
        std::process::exit(1);
    }
}
