//! `corral ark` (Ark's status, or install a version) and `corral doctor`.

use crate::console;
use crate::env;
use crate::herdr;
use crate::permissions::Shell;
use crate::i18n::tr;
use crate::plots;
use crate::theme;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The systems Corral is built for, in the order every table of downloads lists them.
pub const SYSTEMS: [&str; 3] = ["Linux x86_64", "macOS, Apple silicon", "macOS, Intel"];

/// This one, as an index into SYSTEMS and the tables of downloads.
pub const SYSTEM: usize = if cfg!(target_os = "macos") { if cfg!(target_arch = "aarch64") { 1 } else { 2 } } else { 0 };

/// One file for each of SYSTEMS: its name or URL, and its SHA-256.
pub type PerSystem = [(&'static str, &'static str); 3];

/// The Ark version Corral was tested with: the end of its package's name on each system
/// (ark-0.1.252-linux-x64.zip), and that package's SHA-256.
pub const ARK_VERSION: &str = "0.1.252";
const ARK_FILES: PerSystem = [
    ("linux-x64", "7dda5d05b6c4d67e7ae74e70b6bec5fd3bc526b19e222fa78306e14972cf4495"),
    ("darwin-arm64", "aa1186f6e1ad271abaf246fd76e0aa9039cdeeff2cb52147e8887060afd5fb07"),
    ("darwin-x64", "a8df8b55d951732b73fd05e8857b9c4b185b8dc9d6bc307f2ae5dcb84d4cc913"),
];

/// Check a download against the SHA-256 it should have, before anything uses it.
pub fn checked(what: &str, data: &[u8], expected: &str) -> Result<(), String> {
    let actual = crate::sha256::sha256_hex(data);
    if actual == expected.to_ascii_lowercase() {
        return Ok(());
    }
    Err(trf!("{what} doesn't match its SHA-256, so I didn't install it (expected {expected}, got {actual})",
             "{what} no coincide con su SHA-256, así que no lo instalé (esperado {expected}, obtenido {actual})"))
}

/// The SHA-256 GitHub reports for a file of a release (its `digest`), when it has one.
// net: tools: Ark's SHA-256, for a version Corral doesn't carry one for
fn github_digest(repo: &str, tag: &str, file: &str) -> Option<String> {
    let body = download(&format!("https://api.github.com/repos/{repo}/releases/tags/{tag}")).ok()?;
    let release = crate::json::parse(&String::from_utf8_lossy(&body)).ok()?;
    let asset = release.get("assets").arr().iter().find(|a| a.get("name").str() == Some(file))?;
    asset.get("digest").str()?.strip_prefix("sha256:").map(String::from)
}

/// Download `url` (with curl, which the install line needs anyway).
pub fn download(url: &str) -> Result<Vec<u8>, String> {
    // net: tools: what corral install downloads (setup::download)
    let out = Command::new("curl").args(["-fsSL", "--retry", "2", "--connect-timeout", "20", url]).output()
        .map_err(|e| trf!("couldn't run curl: {e}", "no pude ejecutar curl: {e}"))?;
    if !out.status.success() {
        let why = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let why = if why.is_empty() { tr("curl failed", "curl falló").to_string() } else { why };
        return Err(trf!("couldn't download {url}: {why}", "no pude descargar {url}: {why}"));
    }
    Ok(out.stdout)
}

/// Install Ark `version` under ~/.local/share/corral/ark/<version>. The version Corral
/// was tested with is checked against the SHA-256 written above, in Corral's own code;
/// another one, against the SHA-256 GitHub reports for it, and refused if there is none.
pub fn install_ark(version: &str) -> Result<PathBuf, String> {
    let (system, sha) = ARK_FILES[SYSTEM];
    let file = format!("ark-{version}-{system}.zip");
    let url = format!("https://github.com/posit-dev/ark/releases/download/{version}/{file}");
    let expected = if version == ARK_VERSION {
        sha.to_string()
    } else {
        // net: tools
        github_digest("posit-dev/ark", version, &file).ok_or_else(|| trf!(
            "GitHub has no SHA-256 for Ark {version}, so I won't install it; Ark {ARK_VERSION} is the one Corral was tested with",
            "GitHub no tiene un SHA-256 para Ark {version}, así que no lo instalo; Ark {ARK_VERSION} es la que Corral probó"))?
    };
    let zip = download(&url)?;
    checked(&format!("Ark {version}"), &zip, &expected)?;
    let target = env::data_dir().join("ark").join(version);
    std::fs::create_dir_all(&target).map_err(|e| e.to_string())?;
    crate::zip::extract(&zip, &target)?;
    let ark = target.join("ark");
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&ark, std::fs::Permissions::from_mode(0o755)).map_err(|e| format!("{}: {e}", ark.display()))?;
    Ok(target)
}

fn ark_usage() -> &'static str {
    tr("usage: corral ark [--install [VERSION]]", "uso: corral ark [--install [VERSIÓN]]")
}

/// `corral ark [--install [VERSION]]`.
pub fn cmd_ark(args: &[String]) -> Result<(), String> {
    if env::wants_help(args) {
        println!("{}", ark_usage());
        return Ok(());
    }
    match args.first().map(String::as_str) {
        None => {}
        Some("--install") => {
            let version = args.get(1).map(String::as_str).unwrap_or(ARK_VERSION);
            println!("{}", trf!("downloading Ark {version} from posit-dev/ark's published releases",
                                "descargando Ark {version} desde las versiones publicadas de posit-dev/ark"));
            let target = install_ark(version)?;
            println!("{}", trf!("Ark {version} installed in {}", "Ark {version} instalado en {}", target.display()));
        }
        Some(other) => return Err(trf!("unknown option {other}\n{}", "opción desconocida {other}\n{}", ark_usage())),
    }
    let cfg = env::config();
    let ark = console::ark_binary(&cfg);
    let jupyter = env::which("jupyter-console");
    let mut rows = vec![
        ("Ark", ark.as_ref().map(|p| p.display().to_string())
            .unwrap_or_else(|| trf!("not installed (corral ark --install {ARK_VERSION})", "no instalado (corral ark --install {ARK_VERSION})"))),
        ("jupyter-console", jupyter.map(|p| p.display().to_string())
            .unwrap_or_else(|| tr("not installed (optional: corral config ark_frontend jupyter)",
                                  "no instalado (opcional: corral config ark_frontend jupyter)").into())),
        (tr("R console", "consola de R"), format!("{}  (corral config r_console ark|r)", console::r_flavor(&cfg))),
        (tr("Ark frontend", "frente de Ark"),
         if console::jupyter_frontend(&cfg) { "jupyter-console".into() } else { tr("Corral's console (Rust)", "consola de Corral (Rust)").into() }),
    ];
    let spec = env::data_dir().join("jupyter/kernels/ark/kernel.json");
    if spec.is_file() {
        rows.push(("kernel", spec.display().to_string()));
    }
    let width = rows.iter().map(|(label, _)| label.chars().count()).max().unwrap_or(0) + 1;
    for (label, value) in rows {
        println!("{:<width$} {value}", format!("{label}:"));
    }
    Ok(())
}

/// Which of these R packages load (`requireNamespace`), without the user's .Rprofile.
pub fn r_packages(rscript: &Path, pkgs: &[&str]) -> Vec<bool> {
    r_package_versions(rscript, pkgs).into_iter().map(|v| v.is_some()).collect()
}

/// The version of each of `pkgs` that R loads, or None for one it doesn't, in one call.
pub fn r_package_versions(rscript: &Path, pkgs: &[&str]) -> Vec<Option<String>> {
    r_package_versions_and(rscript, pkgs, "", "").0
}

/// r_package_versions, with more R code in the same R process, so asking R something
/// else costs no other call: `first` runs before any package loads, and `then` after the
/// versions; what `then` prints comes back as the lines after them. An error in either
/// doesn't take the versions with it.
pub fn r_package_versions_and(rscript: &Path, pkgs: &[&str], first: &str, then: &str) -> (Vec<Option<String>>, Vec<String>) {
    let list = pkgs.iter().map(|p| format!("\"{p}\"")).collect::<Vec<_>>().join(", ");
    let guarded = |code: &str| if code.is_empty() { String::new() } else { format!("invisible(try({{\n{code}\n}}, silent = TRUE))\n") };
    let probe = format!("{}for (p in c({list})) cat(if (requireNamespace(p, quietly = TRUE)) format(packageVersion(p)) else \"-\", \"\\n\")\n{}",
                        guarded(first), guarded(then));
    let out = Command::new(rscript).args(["--no-init-file", "-e", &probe]).stdin(std::process::Stdio::null()).output();
    let text = out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    let lines: Vec<&str> = text.lines().collect();
    let found: Vec<Option<String>> = lines.iter().map(|l| Some(l.trim().to_string()).filter(|v| !v.is_empty() && v != "-")).collect();
    let rest = lines.iter().skip(pkgs.len()).map(|l| l.trim().to_string()).collect();
    ((0..pkgs.len()).map(|i| found.get(i).cloned().flatten()).collect(), rest)
}

/// "1.5.6 · /path": a program's version, then where it is.
fn shown_at(path: &Path, arg: &str) -> String {
    let v = crate::install::version_of(path, arg);
    if v.is_empty() { path.display().to_string() } else { format!("{v} · {}", path.display()) }
}

/// A program Corral downloads (Fresh, Air, DuckDB): the copy Corral runs, its own, and
/// yours on the PATH when there is one, which Corral leaves to you.
fn tool_detail(name: &str) -> (bool, String) {
    let own = env::corral_tool(name);
    let yours = env::which_yours(name);
    let yours_text = yours.as_ref().map(|p| shown_at(p, "--version"));
    match (own.is_file(), yours_text) {
        (true, None) => (true, trf!("{}, Corral's copy", "{}, la copia de Corral", shown_at(&own, "--version"))),
        (true, Some(y)) => (true, trf!("{}, Corral's copy, the one it runs; yours: {y}", "{}, la copia de Corral, la que usa; la tuya: {y}", shown_at(&own, "--version"))),
        (false, Some(y)) => (true, trf!("{y}, yours: Corral's own copy is missing (corral install brings it)", "{y}, la tuya: falta la copia de Corral (corral install la trae)")),
        (false, None) => (false, tr("not installed: corral install brings it", "no está instalado: corral install lo trae").into()),
    }
}

/// The versions of what you work with that Corral can't pin, as this Corral was tested
/// with them (its live tests, here and on Linux and macOS in CI), by major.minor: a patch
/// release doesn't change what Corral relies on. Yours newer than these usually works;
/// doctor marks it, so that if something fails after an update you know where to look
/// first. herdr's and uv's are the installer's own (HERDR, UV). Set with each version of
/// Corral, to what its live tests ran with (install.html, "Publish a version").
pub const TESTED: &[(&str, &str)] = &[
    ("R", "4.6"),
    ("R: httpgd", "3.0"),
    ("R: jsonlite", "2.1"),
    ("R: nanoparquet", "0.5"),
    ("R: duckdb", "2.0"),
    ("Python", "3.15"),
    ("Python: ipython", "9.19"),
    ("Python: cloudpickle", "3.1"),
    ("Python: pyarrow", "27.0"),
    ("Python: duckdb", "2.0"),
];

/// The version Corral was tested with for one of TESTED's names, or herdr's and uv's.
fn tested(name: &str) -> Option<&'static str> {
    match name {
        "herdr" => Some(crate::install::HERDR.0),
        "uv" => Some(crate::install::UV.0),
        _ => TESTED.iter().find(|(n, _)| *n == name).map(|(_, v)| *v),
    }
}

/// (major, minor) of "4.6.1": what versions are compared by.
fn major_minor(v: &str) -> (u32, u32) {
    let mut it = v.trim_start_matches('v').split('.').map(|x| x.chars().take_while(char::is_ascii_digit).collect::<String>().parse().unwrap_or(0));
    (it.next().unwrap_or(0), it.next().unwrap_or(0))
}

/// "4.7 (Corral was tested with 4.6)" when `found` is newer than the tested version, by
/// major.minor; None when it isn't, or there is nothing to compare.
fn newer_than_tested(name: &str, found: &str) -> Option<String> {
    let t = tested(name)?;
    (!found.is_empty() && major_minor(found) > major_minor(t)).then(|| t.to_string())
}

/// doctor's lines: ✓ fine, ✗ missing or wrong, ! works but newer than what Corral was
/// tested with, or set up in a way to look at (an agent that doesn't ask permission).
#[derive(Default)]
struct Report {
    rows: Vec<(char, String, String)>,
    /// A ! for a version: the legend under the lines explains those.
    newer: bool,
}

impl Report {
    fn warn(&mut self, name: &str, detail: String) {
        self.rows.push(('!', name.to_string(), detail));
    }

    fn check(&mut self, ok: bool, name: &str, detail: String) {
        self.rows.push((if ok { '✓' } else { '✗' }, name.to_string(), detail));
    }

    /// check, with the versions it found (TESTED's names): any newer than Corral was tested
    /// with turns ✓ into !, and says so after the detail.
    fn versioned(&mut self, ok: bool, name: &str, detail: String, versions: &[(&str, &str)]) {
        let newer: Vec<String> = versions.iter().filter_map(|(n, v)| newer_than_tested(n, v).map(|t| {
            let short = n.rsplit(": ").next().unwrap_or(n);
            trf!("{short} {v} (Corral was tested with {t})", "{short} {v} (Corral probó el {t})")
        })).collect();
        if !ok || newer.is_empty() {
            return self.check(ok, name, detail);
        }
        let note = trf!("newer than tested: {}; if something fails, start here", "más nuevo que lo probado: {}; si algo falla, empieza por aquí", newer.join(", "));
        self.rows.push(('!', name.to_string(), format!("{detail} · {note}")));
        self.newer = true;
    }

    fn print(&self) {
        let width = self.rows.iter().map(|r| r.1.chars().count()).max().unwrap_or(0);
        for (mark, name, detail) in &self.rows {
            let pad = width - name.chars().count();
            println!("{mark} {name}{}  {detail}", " ".repeat(pad));
        }
        if self.newer {
            println!("{}", tr("! works, but is newer than the version this Corral was tested with: a likely place to look if something fails after an update.",
                             "! funciona, pero es más nuevo que la versión que probó Corral: un buen lugar para mirar si algo falla después de una actualización."));
        }
    }
}

/// `corral doctor`: what Corral needs and how it is set up, one line each.
pub fn cmd_doctor(args: &[String]) -> Result<(), String> {
    let usage = tr("usage: corral doctor", "uso: corral doctor");
    if env::wants_help(args) {
        println!("{usage}");
        return Ok(());
    }
    if let Some(bad) = args.first() {
        return Err(trf!("unknown option {bad}\n{usage}", "opción desconocida {bad}\n{usage}"));
    }
    let mut report = Report::default();

    let not_on_path = || tr("not on the PATH", "no está en el PATH").to_string();
    let yes = || tr("yes", "sí").to_string();
    let shown = shown_at;
    let me = std::env::current_exe().ok();
    report.check(true, "corral", format!("{} · {}", env!("CARGO_PKG_VERSION"), me.as_deref().map(|p| p.display().to_string()).unwrap_or_default()));
    let herdr_bin = env::which("herdr");
    let herdr_v = herdr_bin.as_ref().map(|p| crate::install::version_of(p, "--version")).unwrap_or_default();
    report.versioned(herdr_bin.is_some(), "herdr", herdr_bin.as_ref().map(|p| shown(p, "--version")).unwrap_or_else(not_on_path), &[("herdr", &herdr_v)]);
    let inside = env::in_herdr();
    report.check(inside, tr("inside herdr", "dentro de herdr"),
          if inside { yes() } else { tr("no (corral works the same, without panes)", "no (corral funciona igual, sin paneles)").into() });
    if herdr_bin.is_some() {
        let label = tr("plugin linked", "plugin enlazado");
        match herdr::cli(&["plugin", "list", "--json"]) {
            Ok(list) => {
                let linked = list.get("plugins").arr().iter()
                    .any(|p| p.get("plugin_id").str() == Some("corral") || p.get("id").str() == Some("corral"));
                report.check(linked, label, if linked { yes() } else { format!("herdr plugin link {}", env::repo().join("herdr").display()) });
            }
            Err(e) => report.check(false, label, e),
        }
    }
    let uv = env::which("uv");
    let uv_v = uv.as_ref().map(|p| crate::install::version_of(p, "--version")).unwrap_or_default();
    report.versioned(uv.is_some(), tr("uv (Python console)", "uv (consola de Python)"), uv.as_ref().map(|p| shown(p, "--version"))
        .unwrap_or_else(|| tr("not on the PATH; https://docs.astral.sh/uv/", "no está en el PATH; https://docs.astral.sh/uv/").into()), &[("uv", &uv_v)]);
    // Python, as R below: the one the console uses here, and its packages' versions.
    if uv.is_some() {
        let here = std::env::current_dir().unwrap_or_else(|_| env::home());
        match crate::versions::console_python(&here) {
            Some((v, path)) => report.versioned(true, "Python", format!("{v} · {}", path.display()), &[("Python", &v)]),
            None => report.check(false, "Python", tr("uv finds none yet; the first Python console brings one", "uv todavía no encuentra uno; la primera consola de Python lo trae").into()),
        }
        match crate::versions::console_packages(&here) {
            Some(found) => {
                let versions: Vec<(String, &str)> = found.iter().map(|(p, v)| (format!("Python: {p}"), v.as_str())).collect();
                let keyed: Vec<(&str, &str)> = versions.iter().map(|(k, v)| (k.as_str(), *v)).collect();
                report.versioned(true, tr("Python: packages", "Python: paquetes"), found.iter().map(|(p, v)| format!("{p} {v}")).collect::<Vec<_>>().join(", "), &keyed)
            }
            None => report.check(false, tr("Python: packages", "Python: paquetes"),
                          tr("not in uv's cache yet; corral install prepares them, or the first Python console", "todavía no están en la caché de uv; corral install los prepara, o la primera consola de Python").into()),
        }
    }
    let cfg = env::config();
    let ark = console::ark_binary(&cfg);
    report.check(ark.is_some(), tr("Ark (R console)", "Ark (consola de R)"), ark.as_ref().map(|p| shown(p, "--version"))
        .unwrap_or_else(|| tr("corral ark --install  (without Ark, the console is plain R)", "corral ark --install  (sin Ark, la consola es R normal)").into()));
    if console::jupyter_frontend(&cfg) {
        let j = env::which("jupyter-console");
        report.check(j.is_some(), tr("jupyter-console (for Ark)", "jupyter-console (para Ark)"),
              j.map(|p| p.display().to_string()).unwrap_or_else(|| "uv tool install jupyter-console".into()));
    }
    report.check(true, tr("R console", "consola de R"),
          if console::r_flavor(&cfg) == "ark" { "Ark".into() } else { tr("plain R (corral config r_console)", "R normal (corral config r_console)").into() });
    let rscript = crate::versions::rscript();
    let r_detail = match (&rscript, cfg.get("r_version").str()) {
        (Some(p), Some(v)) => trf!("{} (R {v}, corral versions r)", "{} (R {v}, corral versions r)", p.display()),
        (Some(_), None) => crate::versions::r_binary().map(|r| shown(&r, "--version")).unwrap_or_else(|e| e),
        // Optional, as Python and SQL are: Corral works without it.
        (None, Some(_)) => crate::versions::r_binary().err().unwrap_or_else(not_on_path),
        (None, None) => tr("optional; not installed, so Corral works in Python and SQL (install R, then corral install)",
                           "opcional; no está instalado, así que Corral funciona en Python y SQL (instala R y después corral install)").into(),
    };
    let r_v = crate::versions::r_binary().map(|r| crate::install::version_of(&r, "--version")).unwrap_or_default();
    report.versioned(rscript.is_some(), "R", r_detail, &[("R", &r_v)]);
    if let Some(r) = &rscript {
        let v = r_package_versions(r, &["httpgd", "jsonlite", "arrow", "nanoparquet", "duckdb"]);
        let with = |i: usize, what: String| match &v[i] { Some(ver) => format!("{ver} · {what}"), None => what };
        let ver = |i: usize| v[i].as_deref().unwrap_or("");
        report.versioned(v[0].is_some(), "R: httpgd", with(0, tr("plots", "gráficos").into()), &[("R: httpgd", ver(0))]);
        report.versioned(v[1].is_some(), "R: jsonlite", with(1, tr("variables in Mirador", "variables en Mirador").into()), &[("R: jsonlite", ver(1))]);
        let parquet = if let Some(ver) = &v[3] {
            Some(format!("nanoparquet {ver}"))
        } else if let Some(ver) = &v[2] {
            Some(trf!("arrow {ver}; nanoparquet is faster and keeps R's memory steady", "arrow {ver}; nanoparquet es más rápido y mantiene estable la memoria de R"))
        } else {
            None
        };
        report.versioned(v[4].is_some(), "R: duckdb", with(4, tr("SQL in R", "SQL en R").into()), &[("R: duckdb", ver(4))]);
        let ok = parquet.is_some();
        let nano = ver(3).to_string();
        report.versioned(ok, "R: parquet", parquet.unwrap_or_else(|| {
            tr("install nanoparquet; until then View() uses CSV", "instala nanoparquet; mientras tanto View() usa CSV").into()
        }), &[("R: nanoparquet", &nano)]);
    }
    let wanted = theme::palette().get("name").str().unwrap_or("").to_string();
    let applied = env::read_json(&theme::palette_file());
    let same = applied.get("name").str() == Some(wanted.as_str());
    let source = if theme::own_theme().is_some() { tr("Corral theme", "tema de Corral") } else { tr("from herdr", "desde herdr") };
    let fix = if same { "" } else { tr("; run `corral theme`", "; corre `corral theme`") };
    report.check(same, tr("theme", "tema"), format!("{wanted} {source}{fix}"));
    let state = env::state_dir();
    let private = env::is_private(&state);
    report.check(private, tr("Corral's files", "archivos de Corral"), if private {
        trf!("{}, only you can open it", "{}, solo tú puedes abrirla", state.display())
    } else {
        trf!("{} is open to others: chmod 700 {}", "{} está abierta a otros: chmod 700 {}", state.display(), state.display())
    });
    // The audit log, and its copy somewhere else (corral config audit_forward) with how the
    // last one went: a copy that stopped arriving is a ✗, since it is why one is set.
    let audit_name = tr("audit log", "registro de auditoría");
    let kept = match crate::audit::keep_days() {
        Some(d) => trf!("{d} days", "{d} días"),
        None => tr("kept for good", "se guarda siempre").to_string(),
    };
    let (copy_ok, said) = match crate::audit::forward_command(&cfg) {
        None => (true, trf!("on this machine only ({kept}); a copy elsewhere: corral config audit_forward",
                            "solo en esta máquina ({kept}); una copia en otro lugar: corral config audit_forward")),
        Some(cmd) => {
            let what = if crate::audit::forward_digest(&cfg) { tr("fingerprints", "huellas") } else { tr("whole lines", "líneas completas") };
            let (mut ok, mut how) = crate::audit::forward_report(&env::read_json(&crate::audit::forward_state_file()), &cmd);
            // Copies that didn't get there are missing from it until they are sent again.
            match crate::audit::copies_waiting(&cfg) {
                0 => {}
                n => {
                    ok = false;
                    how += &if n == 1 { tr("; 1 line didn't get there: corral audit --resend", "; 1 línea no llegó: corral audit --resend").to_string() }
                            else { trf!("; {n} lines didn't get there: corral audit --resend", "; {n} líneas no llegaron: corral audit --resend") };
                }
            }
            let to = crate::audit::forward_shown(&cmd);
            (ok, trf!("{kept} here; {what} copied to {to}; {how}", "{kept} aquí; {what} copiadas a {to}; {how}"))
        }
    };
    // Lines that couldn't be written come first: they are missing from the log itself.
    match crate::audit::write_report() {
        Some((false, lost)) => report.check(false, audit_name, format!("{lost}; {said}")),
        Some((true, lost)) if copy_ok => report.warn(audit_name, format!("{lost}; {said}")),
        // Lines lost before, and the copy failing now: both, with the copy's ✗.
        Some((true, lost)) => report.check(false, audit_name, format!("{lost}; {said}")),
        None => report.check(copy_ok, audit_name, said),
    }
    // Whether the log's lines still follow one another as Corral wrote them (audit::links).
    let chain = tr("audit log links", "enlaces del registro");
    match crate::audit::links() {
        Ok(l) if !l.breaks.is_empty() => report.check(false, chain, trf!("{} break(s); the first, {}; corral audit --verify",
                                                                         "{} corte(s); el primero, {}; corral audit --verify", l.breaks.len(), l.breaks[0])),
        Ok(l) if l.lines > l.unlinked => report.check(true, chain, trf!("{} lines, each following the one it was written after",
                                                                        "{} líneas, cada una sigue a la que tenía al escribirse", l.lines - l.unlinked)),
        Ok(_) => {}
        Err(e) => report.check(false, chain, e),
    }
    // Who reviews a script's decisions (corral config review_agent, review_model), and
    // where that sends it.
    let reviewer = crate::review::Reviewer::chosen();
    let reviews = tr("reviewer", "revisor");
    match reviewer.found() {
        Some(true) => report.check(true, reviews, trf!("{}: a review sends the script to {}", "{}: una revisión envía el script a {}", reviewer.shown(), reviewer.sends_to())),
        Some(false) => report.warn(reviews, reviewer.missing()),
        // Only sh can tell, and doctor doesn't run your reviewer.
        None => report.check(true, reviews, trf!("{}: sh runs it, so Corral can't check it is there before a review",
                                                 "{}: lo corre sh, así que Corral no puede comprobar que esté antes de una revisión", reviewer.shown())),
    }
    // Whether an agent's turn is reviewed at its end, and in which agents (crate::turn).
    let turns = tr("turn review", "revisión del turno");
    if !crate::turn::on() {
        report.check(true, turns, tr("off: an agent's turn reaches you without a review (corral config turn_review on)",
                                     "desactivada: el turno de un agente te llega sin revisión (corral config turn_review on)").into());
    } else {
        match crate::install::turn_hooked() {
            h if h.is_empty() => report.warn(turns, tr("on, but no agent has Corral's end-of-turn hook: corral install adds it",
                                                       "activada, pero ningún agente tiene el hook de fin de turno de Corral: corral install lo agrega").into()),
            h => report.check(true, turns, trf!("a turn that did more than look at the data, in {}; it sends that code, your request and your latest messages before it to the reviewer",
                                                "un turno que hizo más que mirar los datos, en {}; envía ese código, tu pedido y tus últimos mensajes anteriores al revisor", h.join(", "))),
        }
    }
    // Whether a verification's run can be kept from writing outside its copy (crate::contain).
    let verify = "corral verify";
    match crate::contain::available() {
        Ok(how) => report.check(true, verify, trf!("writes only in its copy ({how})", "escribe solo en su copia ({how})")),
        Err(why) => report.warn(verify, trf!("{why}: a script can write outside its copy", "{why}: un script puede escribir fuera de su copia")),
    }
    // The agent the layout opens: as you set it (CORRAL_AGENT, corral config agent), else
    // the first one installed, and how it treats its own shell commands, read here, in this
    // folder (crate::permissions). One that runs them unchecked gets a !: only corral eval
    // keeps to your rules. The command is read as the agent pane's shell will, which the
    // layout types it into: quotes and backslashes taken out, NAME=value before it its
    // environment. What only that shell can expand ($HOME, `…`, ~) Corral doesn't: with it,
    // a settings folder or file may be another than the one Corral would read, and only a
    // flag that turns the checks off is still certain.
    let agent = tr("agent", "agente");
    let (chosen, from) = match std::env::var("CORRAL_AGENT") {
        Ok(a) => (Some(a), "CORRAL_AGENT"),
        Err(_) => (cfg.get("agent").str().map(String::from), "corral config agent"),
    };
    let mut vars: Vec<String> = std::env::vars().map(|(k, v)| format!("{k}={v}")).collect();
    let mut expands = false;
    let (args, which) = match chosen.as_deref().map(str::trim) {
        Some("" | "none") => (None, trf!("none: the agent pane is a shell ({from})", "ninguno: el panel del agente es una shell ({from})")),
        Some(cmd) => {
            let mut words = env::shell_words(cmd);
            expands = words.iter().any(|w| env::expands(w));
            let assigned = words.iter().take_while(|w| env::is_assignment(w)).count();
            vars.extend(words.drain(..assigned));
            // The agent's name, also when an interpreter runs it (node …/gemini).
            let program = crate::permissions::agent_of(&words).map(|(a, _)| a).or(words.first().map(String::as_str)).unwrap_or("");
            let name = env::agent_name(program);
            (Some(words), trf!("{} ({from})", "{} ({from})", name))
        }
        None => match env::first_agent(|c| env::which(c).is_some()) {
            Some(c) => (Some(vec![c.to_string()]), trf!("{}, the first one installed", "{}, el primero que está instalado", env::agent_name(c))),
            None => (None, String::new()),
        },
    };
    let home = env::home();
    let here = std::env::current_dir().ok();
    let place = crate::permissions::Place { home: &home, cwd: here.as_deref(), env: &vars, root: std::path::Path::new("/") };
    // In a sensitive project (or with that profile for all your work), a shell that runs
    // without asking you can read the data around corral eval: auto mode gets a !, and
    // nothing in between an ✗.
    let sensitive = crate::profile::folder_rules(here.as_deref().unwrap_or(&home)).profile == "sensitive";
    match (args.and_then(|a| crate::permissions::of(&a, &place)), which.is_empty()) {
        (_, true) => report.check(false, agent, trf!("none found ({}): the agent pane is a shell",
                                                     "no encontré ninguno ({}): el panel del agente es una shell", env::known_agents())),
        (Some(p), _) if expands && p.shell != Shell::Skips => {
            report.check(true, agent, trf!("{which}: Corral can't tell whether it asks before its shell commands; its command has $, ` or ~, which only its shell expands",
                                           "{which}: Corral no sabe si pregunta antes de sus comandos de shell; su comando tiene $, ` o ~, que solo su shell expande"))
        }
        (Some(p), _) => {
            let (mode, shown) = (&p.mode, p.where_from());
            let gap = crate::permissions::sensitive_gap(p.agent, p.shell).filter(|_| sensitive);
            match p.shell {
                Shell::Skips => {
                    let said = trf!("{which}: doesn't ask permission ({shown}): it runs its shell commands without asking you; only corral eval keeps to your rules",
                                    "{which}: no pide permiso ({shown}): ejecuta sus comandos de shell sin preguntarte; solo corral eval sigue tus reglas");
                    match gap {
                        Some(gap) => report.check(false, agent, format!("{said}; {gap}")),
                        None => report.warn(agent, said),
                    }
                }
                Shell::Reviews => {
                    let by = crate::permissions::reviewer_words(p.agent, mode);
                    let said = trf!("{which}: {mode} mode ({shown}): it runs its shell commands without asking you; {by}",
                                    "{which}: modo {mode} ({shown}): ejecuta sus comandos de shell sin preguntarte; {by}");
                    match gap {
                        Some(gap) => report.warn(agent, format!("{said}; {gap}")),
                        None => report.check(true, agent, said),
                    }
                }
                Shell::Asks => report.check(true, agent, trf!("{which}: asks you before its shell commands ({mode}, {shown})",
                                                              "{which}: te pregunta antes de sus comandos de shell ({mode}, {shown})")),
                Shell::Unknown => {
                    let why = crate::permissions::why_unknown(p.agent, mode, &p.from);
                    report.check(true, agent, trf!("{which}: Corral can't tell whether it asks before its shell commands; {why}",
                                                   "{which}: Corral no sabe si pregunta antes de sus comandos de shell; {why}"))
                }
            }
        }
        (None, _) => report.check(true, agent, which),
    }
    let (mode, why) = plots::image_mode();
    let how = if mode == "kitty" { tr("sharp (Kitty)", "nítidos (Kitty)") } else { tr("with characters", "con caracteres") };
    report.check(mode == "kitty", tr("plots in herdr", "gráficos en herdr"), format!("{how}; {why}"));
    for (name, what) in [("fresh", tr("Fresh (script editor)", "Fresh (editor de scripts)")), ("air", tr("Air (R formatting)", "Air (formato de R)")),
                         ("duckdb", tr("DuckDB (SQL, View())", "DuckDB (SQL, View())"))] {
        let (ok, detail) = tool_detail(name);
        report.check(ok, what, detail);
    }
    let vd = env::which("vd");
    report.check(vd.is_some(), "VisiData", vd.as_ref().map(|p| shown(p, "--version"))
        .unwrap_or_else(|| tr("optional; tables show in Corral's viewer", "opcional; las tablas se ven con el visor de Corral").into()));
    let quarto = env::which("quarto");
    report.check(quarto.is_some(), "Quarto", quarto.as_ref().map(|p| shown(p, "--version"))
        .unwrap_or_else(|| tr("optional; previews .qmd and .Rmd documents (corral preview); Corral doesn't install it",
                              "opcional; muestra documentos .qmd y .Rmd (corral preview); Corral no lo instala").into()));
    let browser = plots::browser_argv("URL");
    let shown = match &browser {
        Some(argv) => {
            let mut parts = vec![Path::new(&argv[0]).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()];
            parts.extend(argv[1..].iter().cloned());
            parts.join(" ")
        }
        None => tr("only shows the URL (CORRAL_BROWSER)", "solo muestra la URL (CORRAL_BROWSER)").into(),
    };
    report.check(browser.is_some(), tr("plot window", "ventana de gráficos"), shown);
    let info = plots::mirador_info();
    let up = plots::mirador_alive(&info, false);
    report.check(true, "Mirador", if up { without_token(info.get("url").str().unwrap_or("")).to_string() } else {
        tr("stopped; it starts with the first plot or with `corral mirador`", "detenido; se inicia con el primer gráfico o con `corral mirador`").into()
    });

    report.print();
    Ok(())
}

/// Mirador's address without its token: doctor's output goes into bug reports, and the
/// token is a credential. `corral mirador` opens it with the token.
fn without_token(url: &str) -> &str {
    url.split('?').next().unwrap_or(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doctor_shows_mirador_without_its_token() {
        assert_eq!(without_token("http://127.0.0.1:8123/?token=abc123"), "http://127.0.0.1:8123/");
        assert_eq!(without_token("http://127.0.0.1:8123/"), "http://127.0.0.1:8123/");
        assert_eq!(without_token(""), "");
    }

    #[test]
    fn newer_is_by_major_minor_only() {
        assert_eq!(major_minor("4.6.1"), (4, 6));
        assert_eq!(major_minor("v0.13.10"), (0, 13));
        assert_eq!(major_minor("26.0.1"), (26, 0));
        assert_eq!(major_minor("9.19.1.dev3"), (9, 19));
        // A patch release isn't newer; a minor or major one is; nothing to compare, nothing said.
        assert_eq!(newer_than_tested("R", "4.6.9"), None);
        assert_eq!(newer_than_tested("R", "4.7.0").as_deref(), Some("4.6"));
        assert_eq!(newer_than_tested("Python: pyarrow", "28.0.0").as_deref(), Some("27.0"));
        assert_eq!(newer_than_tested("R", "4.5.2"), None, "older isn't marked here");
        assert_eq!(newer_than_tested("R", ""), None);
        assert_eq!(newer_than_tested("something else", "9.9"), None);
        // herdr's and uv's come from the installer.
        assert_eq!(tested("uv"), Some(crate::install::UV.0));
        assert!(newer_than_tested("herdr", "99.0.0").is_some());
    }

    #[test]
    fn every_tested_version_is_major_minor() {
        for (name, v) in TESTED {
            assert!(v.split('.').count() == 2 && v.split('.').all(|p| p.parse::<u32>().is_ok()), "{name}: {v}");
        }
    }

    #[test]
    fn checked_compares_the_sha256() {
        let abc = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert!(checked("x", b"abc", abc).is_ok());
        assert!(checked("x", b"abc", &abc.to_uppercase()).is_ok());
        assert!(checked("x", b"abd", abc).is_err());
        assert!(checked("x", b"abc", "").is_err());
    }

    #[test]
    fn ark_has_a_package_and_a_sha256_for_each_system() {
        for (system, sha) in ARK_FILES {
            assert!(["linux-x64", "darwin-arm64", "darwin-x64"].contains(&system), "{system}");
            assert!(sha.len() == 64 && sha.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()), "{system}");
        }
        assert_eq!(SYSTEMS.len(), ARK_FILES.len());
    }
}
