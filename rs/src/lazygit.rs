//! lazygit, when you installed it: `corral lazygit` opens it in a popup over herdr, in
//! the folder of the pane you are in, and the palette lists it only then. Corral neither
//! brings it nor needs it: without it, the action says how to get it.

use crate::env;
use crate::herdr;
use crate::i18n::tr;
use crate::json::Value;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;

/// Whether lazygit is on the PATH.
pub fn installed() -> bool {
    env::which("lazygit").is_some()
}

/// The folder of the pane you are in, as herdr sees it. None outside herdr.
fn pane_folder() -> Option<PathBuf> {
    let id = env::current_pane()?;
    let panes = herdr::panes(env::current_workspace().as_deref()).ok()?;
    folder_of(panes.iter().find(|p| herdr::pane_id(p) == id)?)
}

/// Where what runs in the pane is now (a shell after a `cd`), else where the pane started.
fn folder_of(pane: &Value) -> Option<PathBuf> {
    ["foreground_cwd", "cwd"].iter().filter_map(|k| pane.get(k).str()).map(PathBuf::from).find(|d| d.is_dir())
}

fn usage() -> &'static str {
    tr("usage: corral lazygit   (lazygit, if you installed it, in the folder of the pane you are in)",
       "uso: corral lazygit   (lazygit, si lo instalaste, en la carpeta del panel donde estás)")
}

/// `corral lazygit`: in herdr, lazygit in a popup over the panes, in the folder of the
/// pane you are in; elsewhere, lazygit right here.
pub fn run(args: &[String]) -> Result<(), String> {
    if env::wants_help(args) {
        println!("{}", usage());
        return Ok(());
    }
    if let Some(bad) = args.first() {
        return Err(trf!("unknown option {bad}\n{}", "opción desconocida {bad}\n{}", usage()));
    }
    if !installed() {
        return Err(tr("lazygit isn't installed. Corral doesn't bring it: install it (brew install lazygit on a Mac, \
                       its release from GitHub on Linux and WSL) and this opens it. How: corral-term.dev/docs/editor.html#lazygit",
                      "lazygit no está instalado. Corral no lo trae: instálalo (brew install lazygit en un Mac, \
                       su versión de GitHub en Linux y WSL) y esto lo abre. Cómo: corral-term.dev/docs/editor.html#lazygit").into());
    }
    if env::in_herdr() || std::env::var_os("HERDR_PLUGIN_ID").is_some() {
        let dir = pane_folder().or_else(|| std::env::current_dir().ok()).unwrap_or_else(env::home);
        return crate::vars::open_popup("lazygit", &[("CORRAL_LAZYGIT_DIR", &dir.to_string_lossy())]);
    }
    Err(format!("lazygit: {}", Command::new("lazygit").exec()))
}

/// `corral _lazygit`: what the popup runs, lazygit in CORRAL_LAZYGIT_DIR. The popup closes
/// with it. If the folder is gone or lazygit can't start, the popup says why until Enter:
/// lazygit in another folder could be another repository.
pub fn popup() -> Result<(), String> {
    let dir = std::env::var_os("CORRAL_LAZYGIT_DIR").filter(|d| !d.is_empty()).map(PathBuf::from);
    let err = match dir.as_deref().map(std::env::set_current_dir) {
        Some(Err(e)) => format!("{}: {e}", dir.unwrap_or_default().display()),
        _ => format!("lazygit: {}", Command::new("lazygit").exec()),
    };
    eprintln!("{err}\n\n{}", tr("Press Enter to close.", "Presiona Enter para cerrar."));
    let _ = std::io::stdin().read_line(&mut String::new());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json;

    /// lazygit opens where you are: the folder of what runs in the pane (a shell after a
    /// `cd`), else where the pane started; a folder that is gone doesn't count.
    #[test]
    fn lazygit_opens_in_the_folder_of_the_pane() {
        let tmp = std::env::temp_dir();
        let t = tmp.display();
        let both = json::parse(&format!(r#"{{"pane_id":"w1:p1","cwd":"/","foreground_cwd":"{t}"}}"#)).unwrap();
        assert_eq!(folder_of(&both), Some(tmp.clone()));
        let gone = json::parse(&format!(r#"{{"cwd":"{t}","foreground_cwd":"/no/such/folder"}}"#)).unwrap();
        assert_eq!(folder_of(&gone), Some(tmp.clone()));
        assert_eq!(folder_of(&json::parse(r#"{"pane_id":"w1:p1"}"#).unwrap()), None);
    }
}
