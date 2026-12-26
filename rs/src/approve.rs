//! `corral _approve`: the popups that ask you about an agent's request.
//!
//! - approve (before): the code exactly as it will run, when `corral config agents
//!   ask` is set or the session is marked sensitive (`corral_sensitive()`), and in the
//!   balanced profile when the code is risky, with why. Control and invisible
//!   characters show (␛, ␍, <U+202E>), with a warning, and long lines wrap: nothing the
//!   terminal would hide or cut stays out of sight.
//!   Enter or y runs it; n, Esc or q refuses. r refuses too, with a line you write about
//!   why, which the agent reads, so its next request can take another way. When all it
//!   asks about can be allowed for the rest of the session (crate::risk::grants), a yes
//!   can stop the same from asking until the session ends: Enter itself when each thing
//!   is named exactly (crate::risk::yes_keeps: a call in its script, a credentials file,
//!   an address), and then 1 runs it this once only, and it is for the project too, past
//!   the session, when all of it can last (crate::lasting); a when the name covers more
//!   (overwriting files, any variable of the environment), and then Enter is for this once.
//! - review (after, `corral config agent_output review`): the result exactly as the
//!   agent would get it. Enter or y shares it; n, Esc or q keeps it, and the agent
//!   gets only its structure.
//!
//! - decide: a choice about the analysis an agent asks you to confirm as yours, as the
//!   project's DECISIONS.md would keep it (crate::decisions). Enter or y keeps it; r says
//!   what isn't so.
//! - setting: an agent asks to loosen the harness, with `corral config agents on`
//!   for instance. Enter or y allows it.
//!
//! The answer goes back in a file next to the request. Closing the popup counts as
//! no, and it closes itself when the request is answered or expires. Keys pressed in
//! its first half second don't count: they were meant for the pane you were in.

use crate::env;
use crate::i18n::tr;
use crate::json::Value;
use crate::problem::fold;
use crate::term::{cells, clip, out, visible, wrap, Screen};
use crate::vars::Colors;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// How long a new popup ignores keys: one meant for another pane can't answer it.
const GUARD: Duration = Duration::from_millis(600);

/// The longest note about a refusal, as eval passes it on (eval::NOTE_MAX).
const NOTE_MAX: usize = 500;

/// Give eval the answer, whole (a copy, then moved into place): eval reads the file as
/// soon as it is there and must never read half of it, a note cut short. When that fails
/// (a full disk), nothing is there: the error, and the popup stays open to try again.
fn publish(decision: &std::path::Path, body: &str) -> Result<(), String> {
    env::write_private(decision, body.as_bytes()).map_err(|e| e.to_string())
}

/// The last row while writing why: its label, its keys and the room left for the note,
/// in the widest form that fits `w` (a narrow popup gets shorter words, then none).
fn note_layout(w: usize) -> (&'static str, &'static str, usize) {
    let forms = [
        (tr("Why, for the agent: ", "Por qué, para el agente: "), tr("   Enter refuse with this · Esc back", "   Enter rechazar con esto · Esc volver")),
        (tr("Why: ", "Por qué: "), "   Enter · Esc"),
        ("", ""),
    ];
    for (i, (ask, keys)) in forms.iter().enumerate() {
        // The note's room: what is left after the label, the keys and the cursor.
        let room = w.saturating_sub(ask.chars().count() + keys.chars().count() + 1);
        if room >= 10 || i == forms.len() - 1 {
            return (ask, keys, room);
        }
    }
    unreachable!()
}

/// The last row's choices, (key, words) each, and what follows them, in the widest form
/// that fits `w`: the words get shorter, then go, and what follows goes too. The key that
/// stops it asking names what about while it fits (the same things the reason above
/// lists): `a`, or Enter when `yes_keeps`, with 1 for this once only. How long that holds
/// goes only after the other keys' words are at their shortest. Enter's words stay to the
/// end then, so that a yes never allows more than the popup says.
/// `lasts`: that yes is for the project, not only for this session.
#[allow(clippy::too_many_arguments)]
fn choices_layout(w: usize, yes: &str, no: &str, allow: Option<&str>, yes_keeps: bool, lasts: bool, noting: bool, more: &str) -> (Vec<(String, String)>, String) {
    let once = |short: bool| if short { tr("once", "una vez") } else { tr("only this once", "solo esta vez") };
    let keys = |a: Option<String>, r: &str, short: bool| -> Vec<(String, String)> {
        let (enter, second) = match a {
            Some(a) if yes_keeps => (a, Some(("1".to_string(), once(short).to_string()))),
            a => (yes.to_string(), a.map(|a| ("a".to_string(), a))),
        };
        [
            Some(("Enter".to_string(), enter)),
            second,
            Some(("n".to_string(), no.to_string())),
            noting.then(|| ("r".to_string(), r.to_string())),
        ].into_iter().flatten().collect()
    };
    let (why_long, why_short) = (tr("refuse, saying why", "rechazar diciendo por qué"), tr("say why", "decir por qué"));
    let named = allow.map(|what| if lasts {
        trf!("run it, and don't ask again about {what} in this project", "ejecutarlo y no volver a preguntar por {what} en este proyecto")
    } else {
        trf!("run it, and don't ask again about {what} this session", "ejecutarlo y no volver a preguntar por {what} en esta sesión")
    });
    let unnamed = || allow.map(|_| if lasts {
        tr("run it, don't ask again in this project", "ejecutar y no preguntar más en este proyecto")
    } else {
        tr("run it, don't ask again this session", "ejecutar y no preguntar más en esta sesión")
    }.to_string());
    let short = || allow.map(|_| if yes_keeps { tr("run it, don't ask again", "ejecutar y no preguntar más") } else { tr("don't ask again", "no volver a preguntar") }.to_string());
    // Only the first `said` keys with their words.
    let only = |said: usize, k: Vec<(String, String)>| k.into_iter().enumerate().map(|(i, (k, x))| (k, if i < said { x } else { String::new() })).collect();
    // The last words to go are those of a yes that allows more than this request.
    let least = || allow.filter(|_| yes_keeps).map(|_| tr("don't ask again", "no preguntar más").to_string());
    let forms: Vec<(Vec<(String, String)>, String)> = vec![
        (keys(named, why_long, false), more.to_string()),
        (keys(unnamed(), why_long, false), more.to_string()),
        (keys(unnamed(), why_short, true), more.to_string()),
        (keys(short(), why_short, true), more.to_string()),
        (keys(short(), why_short, true), String::new()),
        (only(2, keys(short(), why_short, true)), String::new()),
        (only(usize::from(yes_keeps), keys(least().or_else(short), why_short, true)), String::new()),
    ];
    let width = |(keys, tail): &(Vec<(String, String)>, String)| -> usize {
        // In terminal cells: a script's name in `a`'s words can have wide characters.
        keys.iter().map(|(k, x)| cells(k) + if x.is_empty() { 0 } else { 1 + cells(x) }).sum::<usize>()
            + 3 * keys.len().saturating_sub(1) + cells(tail)
    };
    let last = forms.len() - 1;
    forms.into_iter().enumerate().find(|(i, f)| width(f) <= w || *i == last).map(|(_, f)| f).unwrap()
}

/// The narrowest row with room to say that a yes allows more than this request: on one
/// narrower, Enter is for this once and `a` for the session, as bare keys.
const KEEPS_WIDTH: usize = 34;

/// A key typed into the note about a refusal: the note as it is after it. None when
/// the key isn't text (a named key such as Enter or an arrow), so it's left to the caller.
fn type_into(note: &str, key: &str) -> Option<String> {
    if key == "backspace" {
        let mut n = note.to_string();
        n.pop();
        return Some(n);
    }
    let mut chars = key.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if !c.is_control() && note.chars().count() < NOTE_MAX => Some(format!("{note}{c}")),
        (Some(c), None) if !c.is_control() => Some(note.to_string()),
        _ => None,
    }
}

/// Words to read on the popup (the agent's line, Corral's reasons) in at most `max` rows
/// of `w` columns, wrapped at word boundaries as the code isn't. When they need more,
/// the last row ends after a whole word with " …".
fn words_in_rows(text: &str, w: usize, max: usize) -> Vec<String> {
    let mut rows = fold(text, w.max(1));
    if rows.len() > max {
        rows.truncate(max);
        if let Some(last) = rows.last_mut() {
            let mut cut = last.clone();
            while cells(&cut) + 2 > w {
                match cut.rfind(' ') {
                    Some(i) => cut.truncate(i),
                    None => break,
                }
            }
            *last = if cells(&cut) + 2 <= w { format!("{cut} …") } else { clip(&format!("{last} …"), w) };
        }
    }
    rows
}

/// The agent's words take up to four rows: a full line (what the code does, and the
/// risky step with why it is needed) on a narrow popup.
const PURPOSE_ROWS: usize = 4;
/// The code rows kept on screen before the agent's words get more than one row.
const MIN_CODE_ROWS: usize = 3;
/// Corral's reasons get at least four rows, so every one shows on a narrow popup.
const WHY_ROWS: usize = 4;

/// The rows Corral's reasons may take on a popup `rows` tall, below which the
/// hidden-character warning takes one more when `hidden`: all they need, as long as
/// three rows of code and one of the agent's words still fit, and four at least. They
/// wrap at whole words, which can take a row more than cutting anywhere did: a fixed
/// four would drop the last reason of a long list even on a tall popup.
fn reason_room(rows: usize, hidden: bool) -> usize {
    rows.saturating_sub(6 + MIN_CODE_ROWS + 1 + usize::from(hidden)).max(WHY_ROWS)
}

/// The rows the agent's words may take on a popup `rows` tall, with Corral's reasons
/// and warning taking `reasons` rows: what Corral found and the code itself come first,
/// so the agent's words take what is left, up to four rows and always one. The code
/// starts below them all and ends three rows above the bottom, where the keys are.
fn purpose_room(rows: usize, reasons: usize) -> usize {
    rows.saturating_sub(6 + MIN_CODE_ROWS + reasons).clamp(1, PURPOSE_ROWS)
}

/// Who asks: the agent herdr sees in that pane, and the pane; or nobody's pane.
fn who(pane: Option<&str>, agent: Option<&str>) -> String {
    let Some(pane) = pane else { return tr("outside herdr (no pane)", "fuera de herdr (sin panel)").into() };
    let name = match agent {
        Some(seen) => env::agent_name(seen),
        None => return trf!("pane {pane}", "panel {pane}"),
    };
    trf!("{name} · pane {pane}", "{name} · panel {pane}")
}

/// The agent that asked, named in herdr's sidebar as needing you while its question is on
/// screen ("claude · needs you"). Not with `approval_notice off`, which leaves only the
/// popup. A file next to the request names the pane, so `corral eval` takes the name back
/// if this popup ends without doing so.
struct Waiting {
    mark: PathBuf,
    pane: String,
}

impl Waiting {
    fn start(req: &Path, pane: &str, agent: &str) -> Option<Waiting> {
        if !crate::eval::notices_on() {
            return None;
        }
        name_waiting(req, pane, agent)?;
        Some(Waiting { mark: waiting_mark(req), pane: pane.to_string() })
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        // The mark stays when herdr didn't take the name back, so eval tries again.
        if crate::herdr::stop_waiting(&self.pane).is_ok() {
            let _ = std::fs::remove_file(&self.mark);
        }
    }
}

/// A `Waiting` started in its own thread, so the popup shows its question and reads keys
/// without waiting on herdr. When the popup ends, the thread is waited for first, so the
/// name is never given after it was taken back.
struct Background(Option<std::thread::JoinHandle<Option<Waiting>>>);

impl Drop for Background {
    fn drop(&mut self) {
        if let Some(thread) = self.0.take() {
            let _ = thread.join();
        }
    }
}

/// Name `agent`, in `pane`, as needing you in herdr's sidebar for the request `req`, with
/// the mark next to it that lets eval take the name back (stop_waiting_for): None when
/// the mark couldn't be written, and then nothing is named; else whether herdr said it
/// took the name. eval names it too, while a question from another workspace waits for
/// you to go there, and only waits when herdr took it.
pub(crate) fn name_waiting(req: &Path, pane: &str, agent: &str) -> Option<bool> {
    // The mark first: if this stops right after naming the agent, eval still finds it.
    std::fs::write(waiting_mark(req), format!("{pane}\n")).ok()?;
    // Kept when herdr answers with an error too: it may have taken the name before its
    // reply was lost, and taking back a name it doesn't have is harmless.
    Some(crate::herdr::show_waiting(pane, agent, &trf!("{agent} · needs you", "{agent} · te necesita")).is_ok())
}

/// The file that says a request's agent is named as waiting, next to the request.
fn waiting_mark(req: &Path) -> PathBuf {
    req.with_extension("waiting")
}

/// Take back the name a popup gave the agent for `req`, if its mark is still there: the
/// popup ended without doing so (closed or stopped). Nothing when there is no mark.
pub(crate) fn stop_waiting_for(req: &Path) {
    let mark = waiting_mark(req);
    let Ok(text) = std::fs::read_to_string(&mark) else { return };
    if let Some(pane) = text.lines().next() {
        let _ = crate::herdr::stop_waiting(pane);
    }
    let _ = std::fs::remove_file(&mark);
}

const RESET: &str = "\x1b[0m";
const BOLD: &str = "\x1b[1m";

pub fn run(_args: &[String]) -> Result<(), String> {
    let req = PathBuf::from(std::env::var("CORRAL_REQUEST").map_err(|_| tr("CORRAL_REQUEST is missing", "falta CORRAL_REQUEST"))?);
    let r = env::read_json(&req);
    let decision = PathBuf::from(r.get("decision").str().ok_or(tr("the request has no decision file", "la petición no tiene archivo de respuesta"))?);
    let reviewing = r.get("kind").str() == Some("review");
    let setting = r.get("setting").clone();
    let changing = !setting.is_null();
    // Quarto's preview about to run a document's code (crate::quarto): the document's
    // name, and whether a change to it, which anyone may have made, is what asks.
    // A file's name as text: a control character in it would act on the terminal.
    let preview = r.get("preview").str().map(|name| crate::term::visible(name, false).0);
    let changed = r.get("changed") == &Value::Bool(true);
    let render = r.get("render") == &Value::Bool(true);
    // `corral verify` about to rerun a script in a copy of its project (crate::verify).
    let verify = r.get("verify").str().map(|name| crate::term::visible(name, false).0);
    // An agent asking you to approve a verified script's results to go out (crate::approved):
    // the body is what the verification found, not code.
    let release = r.get("release").str().map(|name| crate::term::visible(name, false).0);
    // A decision of yours an agent asks you to confirm (crate::decisions): its project.
    let decide = r.get("decide").str().map(|name| crate::term::visible(name, false).0);
    // A shell command of the agent's own about to run R or Python code (crate::gate).
    let shell = r.get("shell").str().is_some();
    // A script or code an agent wants run apart from your consoles (crate::jobs): its
    // name, empty for code.
    let job = r.get("job").str().map(|name| crate::term::visible(name, false).0);
    let lang = match r.get("lang").str() {
        Some("python") => "Python",
        Some("sql") => "SQL",
        _ => "R",
    };
    let agent_pane = r.get("agent_pane").str();
    // The agent herdr sees in that pane, looked up once: the popup names it, and so does
    // herdr's sidebar while the question waits.
    let agent_name = agent_pane.and_then(crate::herdr::agent_in);
    let agent = who(agent_pane, agent_name.as_deref());
    // What goes on screen: the code to approve, the result to review, or the setting.
    let mut body = if changing {
        format!("{}: {} → {}\n\n{}", setting.get("key").str().unwrap_or(""), setting.get("from").str().unwrap_or(""),
                setting.get("to").str().unwrap_or(""), setting.get("meaning").str().unwrap_or(""))
    } else {
        r.get(if reviewing { "text" } else { "code" }).str().unwrap_or("").to_string()
    };
    // In the balanced profile, why this request asks: what crate::risk found in it.
    let why: Vec<String> = r.get("why").arr().iter().filter_map(|w| w.str().map(String::from)).collect();
    // Written out like the code: a reason can quote the code (a variable's name), and a
    // control character in it must not move or hide anything on the popup.
    let why = (!why.is_empty()).then(|| visible(&trf!("Asks because it {}", "Pregunta porque {}", why.join("; ")), false).0);
    // What the agent says the code does and why (corral eval --why): its words, labeled as
    // such, above Corral's own reason; shown as text, as the code is.
    let purpose = r.get("purpose").str().map(str::trim).filter(|p| !p.is_empty())
        .map(|p| visible(&trf!("The agent says: {p}", "Según el agente: {p}"), false).0);
    // What a yes can allow for the rest of the session, when the request offers it, and
    // whether a plain one does.
    let allow = r.get("allow").str().filter(|_| !(reviewing || changing)).map(String::from);
    let yes_keeps = allow.is_some() && r.get("yes_keeps") == &Value::Bool(true);
    let lasts = allow.is_some() && r.get("lasts") == &Value::Bool(true);
    let plots = r.get("plots").num().unwrap_or(0.0) as usize;
    if reviewing && plots > 0 {
        body += &format!("\n\n{}", trf!("+ {plots} new plot(s), shared as PNG if you share this", "+ {plots} gráfico(s) nuevo(s), que se comparten como PNG si compartes esto"));
    }
    let output = match r.get("output").str() {
        Some("structure") => tr("it will only see the structure of the result", "solo verá la estructura del resultado"),
        Some("review") => tr("you'll see the result before it does", "verás el resultado antes que el agente"),
        _ if r.get("restricted") == &Value::Bool(true) => tr("it will only see the structure of the result", "solo verá la estructura del resultado"),
        _ => tr("it will see what the code prints, and new plots", "verá lo que imprima el código, y los gráficos nuevos"),
    };
    // Each line as it really is: control and invisible characters shown, so what you
    // approve is what runs (and, in a review, what the agent gets). A result keeps
    // its text without its colors.
    let lines: Vec<(String, bool)> = body.lines().map(|l| visible(l, reviewing)).collect();
    let hidden = lines.iter().any(|(_, h)| *h);
    let numbered = !(reviewing || changing || release.is_some() || decide.is_some());
    let numw = lines.len().to_string().len();
    // The lines cut to the popup's width, with each line's number on its first row.
    let mut rows_for: (usize, Vec<(Option<usize>, String)>) = (usize::MAX, Vec::new());

    let answer_session = || publish(&decision, "run-session");
    // Refused, with what the user wrote about why: the word, then the note on its own line.
    let answer_with_note = |note: &str| publish(&decision, &format!("refuse\n{}", note.trim()));
    // An answer that couldn't be saved (a full disk): said on the popup, which stays open.
    let mut failed: Option<String> = None;
    // The approve popup's `r`: refuse and say why. None until it's pressed.
    let mut note: Option<String> = None;
    let noting = !(reviewing || changing);
    let answer = |yes: bool| {
        let word = match (reviewing, changing, yes) {
            (_, true, true) => "allow",
            (_, true, false) => "refuse",
            (false, _, true) => "run",
            (false, _, false) => "refuse",
            (true, _, true) => "share",
            (true, _, false) => "keep",
        };
        publish(&decision, word)
    };
    let Some(scr) = Screen::enter(false) else {
        let _ = answer(false);
        return Err(tr("no terminal to ask in", "no hay una terminal donde preguntar").into());
    };
    // While the question is on screen, herdr's sidebar names the agent that asked as needing you.
    let _waiting = Background(agent_pane.zip(agent_name.clone()).map(|(pane, agent)| {
        let (req, pane) = (req.clone(), pane.to_string());
        std::thread::spawn(move || Waiting::start(&req, &pane, &agent))
    }));
    let opened = Instant::now();
    let mut top = 0usize;
    let mut drawn: (usize, usize, usize, Option<String>, Option<String>) = (0, 0, usize::MAX, None, None);
    loop {
        let (cols, rows) = scr.size();
        let w = cols.saturating_sub(4);
        let yes_keeps = yes_keeps && w >= KEEPS_WIDTH;
        let why_rows = why.as_ref().map(|t| words_in_rows(t, w, reason_room(rows, hidden))).unwrap_or_default();
        let room = purpose_room(rows, (why_rows.len() + usize::from(hidden)).max(1));
        let purpose_rows = purpose.as_ref().map(|t| words_in_rows(t, w, room)).unwrap_or_default();
        let extra = purpose_rows.len() + (why_rows.len() + usize::from(hidden)).max(1) - 1;
        let area = rows.saturating_sub(7 + extra).max(1);
        let text_w = w.saturating_sub(if numbered { numw + 2 } else { 0 }).max(1);
        if rows_for.0 != text_w {
            rows_for = (text_w, lines.iter().enumerate()
                .flat_map(|(n, (l, _))| if decide.is_some() { words_in_rows(l, text_w, usize::MAX) } else { wrap(l, text_w) }.into_iter().enumerate().map(move |(k, r)| ((k == 0).then_some(n + 1), r)))
                .collect());
        }
        let shown = &rows_for.1;
        top = top.min(shown.len().saturating_sub(area));
        let state = (cols, rows, top, note.clone(), failed.clone());
        if drawn != state {
            drawn = state;
            let c = Colors::load();
            let previewing = preview.as_deref().map(|name| if changed {
                trf!("{name} changed: Quarto's preview would run this", "{name} cambió: la vista previa de Quarto ejecutaría esto")
            } else if render {
                trf!("An agent wants to render {name}: Quarto runs this", "Un agente quiere renderizar {name}: Quarto ejecuta esto")
            } else {
                trf!("An agent wants to preview {name}: Quarto runs this", "Un agente quiere la vista previa de {name}: Quarto ejecuta esto")
            });
            let verifying = verify.as_deref().map(|name| trf!("An agent wants to verify {name}: Corral reruns it from scratch",
                                                              "Un agente quiere verificar {name}: Corral lo vuelve a correr desde cero"));
            let releasing = release.as_deref().map(|name| trf!("An agent asks you to approve {name} to go out",
                                                                "Un agente te pide aprobar {name} para que salga"));
            let apart = job.as_deref().map(|name| if name.is_empty() {
                trf!("An agent wants to run this in a {lang} of its own", "Un agente quiere ejecutar esto en un {lang} propio")
            } else {
                trf!("An agent wants to run {name} in a {lang} of its own", "Un agente quiere ejecutar {name} en un {lang} propio")
            });
            let title = match (reviewing, lang) {
                _ if apart.is_some() => apart.as_deref().unwrap_or(""),
                _ if decide.is_some() => tr("An agent asks: is this what you decided?", "Un agente pregunta: ¿esto es lo que decidiste?"),
                _ if releasing.is_some() => releasing.as_deref().unwrap_or(""),
                _ if verifying.is_some() => verifying.as_deref().unwrap_or(""),
                _ if shell => tr("An agent wants to run this in its own shell", "Un agente quiere ejecutar esto en su propia terminal"),
                _ if previewing.is_some() => previewing.as_deref().unwrap_or(""),
                _ if changing => tr("An agent wants to change a Corral setting", "Un agente quiere cambiar un ajuste de Corral"),
                (false, "R") => tr("An agent wants to run this in your R console", "Un agente quiere ejecutar esto en tu consola de R"),
                (false, _) => tr("An agent wants to run this in your Python console", "Un agente quiere ejecutar esto en tu consola de Python"),
                (true, _) => tr("Share this result with the agent?", "¿Compartir este resultado con el agente?"),
            };
            let sub = if release.is_some() && r.get("rerun") == &Value::Bool(false) {
                trf!("from {agent} · what one run left, not rerun from scratch; the decision is yours",
                     "desde {agent} · lo que dejó una corrida, sin rehacerla desde cero; la decisión es tuya")
            } else if release.is_some() {
                trf!("from {agent} · what Corral found when it reran the script from scratch; the decision is yours",
                     "desde {agent} · lo que Corral encontró al volver a correr el script desde cero; la decisión es tuya")
            } else if let Some(project) = &decide {
                trf!("from {agent} · a yes keeps it in {project}/{}, for every review",
                     "desde {agent} · un sí la guarda en {project}/{}, para cada revisión", crate::decisions::FILE)
            } else if job.is_some() {
                trf!("from {agent} · apart from your consoles; corral jobs stop ends it · {output}",
                     "desde {agent} · aparte de tus consolas; corral jobs stop lo detiene · {output}")
            } else if shell {
                trf!("from {agent} · outside your consoles: Corral read the code it runs, and you won't see its result",
                     "desde {agent} · fuera de tus consolas: Corral leyó el código que ejecuta, y no verás su resultado")
            } else if verify.is_some() {
                trf!("from {agent} · in a copy of the project, apart from your consoles: your files don't change",
                     "desde {agent} · en una copia del proyecto, aparte de tus consolas: tus archivos no cambian")
            } else if preview.is_some() && changed {
                tr("whoever saved it, you or an agent · Quarto runs it apart from your consoles, for your browser",
                   "lo haya guardado quien sea, tú o un agente · Quarto lo ejecuta aparte de tus consolas, para tu navegador").to_string()
            } else if preview.is_some() && render {
                trf!("from {agent} · Quarto runs it apart from your consoles, and writes the finished document",
                     "desde {agent} · Quarto lo ejecuta aparte de tus consolas, y escribe el documento terminado")
            } else if preview.is_some() {
                trf!("from {agent} · Quarto runs it apart from your consoles, for your browser",
                     "desde {agent} · Quarto lo ejecuta aparte de tus consolas, para tu navegador")
            } else if changing {
                trf!("from {agent} · an agent can't loosen Corral's rules on its own, so you decide",
                     "desde {agent} · un agente no puede aflojar las reglas de Corral por su cuenta, así que decides tú")
            } else if reviewing {
                trf!("from {agent} · exactly what it would get; keep it and it gets only the structure",
                     "desde {agent} · lo que recibiría; si te lo guardas, recibe solo la estructura")
            } else {
                trf!("from {agent} · {output}", "desde {agent} · {output}")
            };
            let mut f = String::from("\x1b[2J");
            f += &format!("\x1b[2;3H{}{BOLD}{}{RESET}", c.accent, clip(title, w));
            f += &format!("\x1b[3;3H{}{}{RESET}", c.muted, clip(&sub, w));
            let mut line = 4;
            for row in &purpose_rows {
                f += &format!("\x1b[{line};3H{}{}{RESET}", c.text, clip(row, w));
                line += 1;
            }
            for row in &why_rows {
                f += &format!("\x1b[{line};3H{}{BOLD}{}{RESET}", c.accent, clip(row, w));
                line += 1;
            }
            if hidden {
                let warn = if reviewing {
                    tr("⚠ This result has control or invisible characters: here they show as ␛, ␍ or <U+…>",
                       "⚠ Este resultado tiene caracteres de control o invisibles: aquí se ven como ␛, ␍ o <U+…>")
                } else {
                    tr("⚠ This code has control or invisible characters: here they show as ␛, ␍ or <U+…>",
                       "⚠ Este código tiene caracteres de control o invisibles: aquí se ven como ␛, ␍ o <U+…>")
                };
                f += &format!("\x1b[{line};3H{}{BOLD}{}{RESET}", c.accent, clip(warn, w));
            }
            for (i, (n, text)) in shown.iter().skip(top).take(area).enumerate() {
                if numbered {
                    let n = n.map(|n| n.to_string()).unwrap_or_default();
                    f += &format!("\x1b[{};3H{}{n:>numw$}{RESET}  {}{text}{RESET}", 5 + extra + i, c.dim, c.text);
                } else {
                    f += &format!("\x1b[{};3H{}{text}{RESET}", 5 + extra + i, c.text);
                }
            }
            let below = shown.len().saturating_sub(top + area);
            let more = if below > 0 {
                trf!(" · ↓ {below} more below", " · ↓ {below} más abajo")
            } else if shown.len() > area {
                tr(" · ↑↓ scroll", " · ↑↓ desplazar").to_string()
            } else {
                String::new()
            };
            let (yes, no) = if release.is_some() {
                (tr("approve it", "aprobarlo"), tr("not yet", "todavía no"))
            } else if decide.is_some() {
                (tr("yes, keep it", "sí, guardarla"), tr("no", "no"))
            } else if changing {
                (tr("allow it", "permitirlo"), tr("refuse", "rechazarlo"))
            } else if reviewing {
                (tr("share it", "compartirlo"), tr("keep it to myself", "guardármelo"))
            } else {
                (tr("run it", "ejecutarlo"), tr("refuse", "rechazarlo"))
            };
            if let Some(e) = &failed {
                let msg = trf!("Couldn't save your answer ({e}): press it again", "No pude guardar tu respuesta ({e}): vuelve a presionarla");
                f += &format!("\x1b[{};3H{}{BOLD}{}{RESET}", rows.saturating_sub(2), c.accent, clip(&msg, w));
            }
            if let Some(n) = &note {
                // Writing why: the agent reads it with the refusal.
                let (ask, keys, room) = note_layout(w);
                // The end of what you typed, when it's longer than the room.
                let tail: String = { let all: Vec<char> = n.chars().collect(); all[all.len().saturating_sub(room)..].iter().collect() };
                f += &format!("\x1b[{};3H{}{BOLD}{ask}{RESET}{}{tail}{}▏{RESET}{}{keys}{RESET}", rows.saturating_sub(1),
                              c.accent, c.text, c.accent, c.muted);
            } else {
                let (keys, tail) = choices_layout(w, yes, no, allow.as_deref(), yes_keeps, lasts, noting, &more);
                let mut line = String::new();
                for (i, (key, words)) in keys.iter().enumerate() {
                    let gap = if i > 0 { "   " } else { "" };
                    let words = if words.is_empty() { String::new() } else { format!(" {words}") };
                    line += &format!("{}{gap}{}{BOLD}{key}{RESET}{}{words}", c.muted, c.text, c.muted);
                }
                f += &format!("\x1b[{};3H{line}{}{tail}{RESET}", rows.saturating_sub(1), c.muted);
            }
            out(&f);
        }
        let Some(key) = scr.key(500) else {
            if decision.exists() {
                return Ok(()); // answered or expired: nothing left to ask
            }
            continue;
        };
        let answering = matches!(key.as_str(), "enter" | "y" | "Y" | "n" | "N" | "esc" | "q" | "quit" | "a" | "A" | "1" | "r" | "R");
        if answering && opened.elapsed() < GUARD {
            continue; // typed for the pane you were in, before this popup showed up
        }
        // Writing why: text goes into the note; Enter refuses with it, Esc goes back.
        if let Some(n) = note.as_ref() {
            match key.as_str() {
                "enter" => match answer_with_note(n) {
                    Ok(()) => return Ok(()),
                    Err(e) => failed = Some(e),
                },
                "esc" => note = None,
                "quit" => match answer(false) {
                    Ok(()) => return Ok(()),
                    Err(e) => failed = Some(e),
                },
                k => {
                    if let Some(next) = type_into(n, k) {
                        note = Some(next);
                    }
                }
            }
            continue;
        }
        match key.as_str() {
            "enter" | "y" | "Y" if yes_keeps => match answer_session() {
                Ok(()) => return Ok(()),
                Err(e) => failed = Some(e),
            },
            "1" if !yes_keeps => {}
            "enter" | "y" | "Y" | "1" => match answer(true) {
                Ok(()) => return Ok(()),
                Err(e) => failed = Some(e),
            },
            "n" | "N" | "esc" | "q" | "quit" => match answer(false) {
                Ok(()) => return Ok(()),
                Err(e) => failed = Some(e),
            },
            "a" | "A" if allow.is_some() => match answer_session() {
                Ok(()) => return Ok(()),
                Err(e) => failed = Some(e),
            },
            "r" | "R" if noting => note = Some(String::new()),
            "down" | "j" => top += 1,
            "up" | "k" => top = top.saturating_sub(1),
            // A page is what shows: the rows left after the reasons and the warning.
            "pgdn" | " " => top += area,
            "pgup" => top = top.saturating_sub(area),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The agent's line and Corral's reasons wrap at whole words, in their rows at most,
    /// and one cut short ends after a whole word with " …".
    #[test]
    fn words_wrap_whole_and_say_when_there_is_more() {
        assert_eq!(words_in_rows("Overwrites out.csv, which the weekly report reads", 20, 4),
                   ["Overwrites out.csv,", "which the weekly", "report reads"]);
        assert_eq!(words_in_rows("one two three four five six", 9, 2), ["one two", "three …"]);
        // A full last row gives up its last word for the mark.
        assert_eq!(words_in_rows("alpha beta gamma delta", 10, 1), ["alpha …"]);
        // A word longer than the row is cut, as nothing else fits.
        assert_eq!(words_in_rows("abcdefghijklmnop", 5, 1), ["abcd…"]);
        assert!(words_in_rows("", 20, 4).iter().all(|r| r.is_empty()));
        // Six kinds of risk at once, as the popup words them: at 59 columns cutting
        // anywhere fit four rows and whole words take five, which a tall popup now gives.
        let six = crate::risk::reasons("unlink('a'); system('ls'); download.file(u, 'f'); install.packages('x'); \
                                        eval(parse(text = s)); q()", "r");
        let text = format!("Asks because it {}", six.iter().filter(|r| r.asks).map(|r| r.text.as_str()).collect::<Vec<_>>().join("; "));
        let rows = words_in_rows(&text, 59, reason_room(30, false));
        assert!(rows.len() > WHY_ROWS && !rows.concat().contains('…'), "{rows:?}");
        assert_eq!(rows.join(" "), text);
    }

    /// The agent's words give way to Corral's reasons and the code: on a short popup they
    /// shrink, to one row at least, so three rows of code stay on screen above the keys
    /// whenever the popup has room for them.
    #[test]
    fn the_agents_words_leave_room_for_the_code() {
        assert_eq!(purpose_room(12, 3), 1);
        assert_eq!(purpose_room(12, 1), 2);
        assert_eq!(purpose_room(40, 4), PURPOSE_ROWS);
        // Corral's reasons: four rows at least, and on a taller popup all they need, with
        // three rows of code and one of the agent's words left.
        assert_eq!(reason_room(12, false), WHY_ROWS);
        assert_eq!(reason_room(30, false), 20);
        assert_eq!(reason_room(30, true), 19);
        // Where the floor of four doesn't bind, from 15 rows, the code keeps its three.
        for rows in 15..60 {
            let reasons = reason_room(rows, true) + 1;
            let room = purpose_room(rows, reasons);
            assert!(rows.saturating_sub(7 + room + reasons - 1) >= MIN_CODE_ROWS, "{rows}");
        }
        assert_eq!(purpose_room(5, 5), 1);
        for rows in 8..60 {
            for reasons in 1..=5 {
                let room = purpose_room(rows, reasons);
                // As the popup lays it out: code from row 5 + extra to rows - 3.
                let extra = room + reasons - 1;
                let area = rows.saturating_sub(7 + extra);
                if room > 1 {
                    assert!(area >= MIN_CODE_ROWS, "{rows} rows, {reasons} reasons: {room} for the agent, {area} for the code");
                }
            }
        }
    }

    /// What you type about a refusal: text and backspace, never a named key or a control
    /// character, and no more than eval passes on.
    /// The last row fits the popup: the words get shorter as it narrows, then go.
    #[test]
    fn the_last_row_fits_a_narrow_popup() {
        let row = |w: usize, keeps: bool| {
            let (keys, tail) = choices_layout(w, "run it", "refuse", Some("overwriting files"), keeps, false, true, " · ↓ 3 more below");
            keys.iter().map(|(k, x)| if x.is_empty() { k.clone() } else { format!("{k} {x}") }).collect::<Vec<_>>().join("   ") + &tail
        };
        for w in [120, 80, 60, 40, KEEPS_WIDTH, 30, 20] {
            for keeps in [false, w >= KEEPS_WIDTH] {
                let r = row(w, keeps);
                assert!(r.chars().count() <= w.max(17), "{w}: {r}");
                assert!(r.starts_with("Enter") && r.contains("   n") && r.contains("   r"), "{w}: {r}");
                assert!(r.contains(if keeps { "   1" } else { "   a" }), "{w}: {r}");
            }
        }
        assert!(row(120, false).contains("refuse, saying why") || crate::i18n::es());
        // A yes that also stops it asking says so, for as long as the row has words.
        let keeps = |w: usize| choices_layout(w, "run it", "refuse", Some("Sys.getenv (functions/common.R)"), true, false, true, "").0;
        assert!(keeps(200)[0].1.contains("Sys.getenv (functions/common.R)") && keeps(200)[1] == ("1".to_string(), tr("only this once", "solo esta vez").to_string()), "{:?}", keeps(200));
        for w in KEEPS_WIDTH..200 {
            let k = keeps(w);
            assert!(k[0].1.contains(tr("don't ask again", "no volver a preguntar")) || k[0].1.contains(tr("don't ask again", "no preguntar más")), "{w}: {k:?}");
        }
        // One for the project says so, while there is room for it.
        let lasts = |w: usize| choices_layout(w, tr("run it", "ejecutarlo"), tr("refuse", "rechazarlo"), Some("$DB_PASSWORD"), true, true, true, "").0[0].1.clone();
        assert!(lasts(200).contains("$DB_PASSWORD") && lasts(200).contains(tr("in this project", "en este proyecto")), "{}", lasts(200));
        assert!(!lasts(110).contains("$DB_PASSWORD") && lasts(110).contains(tr("in this project", "en este proyecto")), "{}", lasts(110));
        assert!((95..200).all(|w| lasts(w).contains(tr("in this project", "en este proyecto"))), "{}", lasts(95));
        assert!((KEEPS_WIDTH..200).all(|w| !lasts(w).contains(tr("this session", "esta sesión"))));
        // `a` names what it allows while it fits, then says only that it stops asking.
        let wide = choices_layout(200, "run it", "refuse", Some("sys.source (functions/canal.R)"), false, false, true, "").0;
        assert!(wide[1].1.contains("sys.source (functions/canal.R)"), "{wide:?}");
        let mid = choices_layout(100, "run it", "refuse", Some("Sys.getenv (functions/common.R), .env (functions/common.R)"), false, false, true, "").0;
        assert_eq!(mid[1].0, "a");
        assert!(!mid[1].1.contains("Sys.getenv") && !mid[1].1.is_empty(), "{mid:?}");
        // Measured in cells: a name of wide characters that fits by count but not on screen.
        let wide_name = format!("sys.source (functions/{}.R)", "漢".repeat(30));
        let (keys, tail) = choices_layout(140, "run it", "refuse", Some(&wide_name), false, false, true, "");
        let row = keys.iter().map(|(k, x)| if x.is_empty() { k.clone() } else { format!("{k} {x}") }).collect::<Vec<_>>().join("   ") + &tail;
        assert!(cells(&row) <= 140, "{row}");
        for w in [100, 60, 40, 25, 12] {
            let (ask, keys, room) = note_layout(w);
            assert!(ask.chars().count() + keys.chars().count() + room + 1 <= w.max(1) || room == 0, "{w}");
        }
        assert!(note_layout(40).2 >= 10);
    }

    #[test]
    fn a_note_takes_text_only() {
        assert_eq!(type_into("use a te", "m").as_deref(), Some("use a tem"));
        assert_eq!(type_into("abc", "backspace").as_deref(), Some("ab"));
        assert_eq!(type_into("", "backspace").as_deref(), Some(""));
        assert_eq!(type_into("x", " ").as_deref(), Some("x "));
        assert_eq!(type_into("ñand", "ú").as_deref(), Some("ñandú"));
        assert_eq!(type_into("x", "enter"), None);
        assert_eq!(type_into("x", "down"), None);
        assert_eq!(type_into("x", "\x1b"), None);
        let full = "a".repeat(NOTE_MAX);
        assert_eq!(type_into(&full, "b").as_deref(), Some(full.as_str()));
    }
}
