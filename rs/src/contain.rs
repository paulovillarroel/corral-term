//! Keeps a run's writes inside the folders it may write to. A verification's run (crate::
//! verify) writes in its own folder (the copy of the project, its temporary files), the
//! caches R, uv and Python's libraries keep, the Pythons uv installs, and the virtual
//! environment or renv library the copy links to; nothing else on disk can be written,
//! created, removed or renamed. Reading isn't restricted: a script's data can be anywhere.
//!
//! Without this, a script that builds its output paths from a config pointing outside the
//! project (a team's shared drive, say) wrote there during a verification, past the copy,
//! and the receipt didn't list it.
//!
//! On Linux (WSL included) it is Landlock, from its third version, in the kernel since 6.2
//! (2023), the first that also keeps a file outside from being emptied: R or uv restricts
//! itself right before it starts, and whatever it starts inherits that. On macOS
//! it is sandbox-exec, with a Seatbelt profile. Neither needs root or anything installed.
//! Where neither can be had (an older kernel, Landlock turned off, a macOS process already
//! in a sandbox of its own), the run isn't contained, and the receipt and the report say so.

use crate::i18n::tr;
use std::path::{Path, PathBuf};
use std::process::Command;

/// How a run was contained (`landlock`, `seatbelt`), or why it wasn't.
pub(crate) type Containment = Result<&'static str, String>;

/// What `writes_only_in` leaves the caller to keep until the run has started.
pub(crate) struct Kept {
    #[cfg(target_os = "linux")]
    _ruleset: Option<std::os::fd::OwnedFd>,
}

/// Whether runs can be contained here, and how: what `corral doctor` says.
pub(crate) fn available() -> Containment {
    imp::available()
}

/// Makes `cmd` able to write only beneath the folders in `allowed` (each must exist).
/// The caller keeps the returned `Kept` until `cmd` has spawned.
pub(crate) fn writes_only_in(cmd: &mut Command, allowed: &[PathBuf]) -> (Containment, Kept) {
    imp::writes_only_in(cmd, allowed)
}

/// Where uv keeps its cache and the Pythons it installs (cache, python), from its variables
/// alone: no uv.toml counts, the project's nor one above `at`, since one could name any
/// folder. A Python run writes there. Made when they aren't there yet.
pub(crate) fn uv_dirs(uv: &Path, at: &Path) -> (Option<PathBuf>, Option<PathBuf>) {
    let dir = |what: &str| {
        // net: local: uv only says where its folders are
        let out = Command::new(uv).args([what, "dir", "--no-config"]).current_dir(at).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).output().ok()?;
        let dir = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
        (out.status.success() && dir.is_absolute()).then(|| {
            let _ = std::fs::create_dir_all(&dir);
            dir
        })
    };
    (dir("cache"), dir("python"))
}

/// The folders a verification's run may write in, besides its own (`own`: the copy's, its
/// temporary files' and uv's, from uv_dirs): /dev, the caches, the Pythons uv installs, and
/// the tools' folders the copy links to from `root` (`linked`; .git isn't among them). Only
/// those that exist, each as its real path.
pub(crate) fn verify_allowed(own: &[&Path], root: &Path, linked: &[&str]) -> Vec<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let var = |k: &str| std::env::var_os(k).map(PathBuf::from).filter(|p| p.is_absolute());
    let mut folders: Vec<PathBuf> = own.iter().map(|p| p.to_path_buf()).collect();
    folders.push(PathBuf::from("/dev"));
    // Caches: uv's (its own or XDG's), R's and the libraries' (fonts, matplotlib…), and the
    // Pythons uv installs. Made when they aren't there yet, as on a new machine: inside the
    // run, R or uv couldn't make them.
    let caches = [
        var("XDG_CACHE_HOME").or_else(|| home.as_ref().map(|h| h.join(".cache"))),
        var("UV_CACHE_DIR"),
        var("UV_PYTHON_INSTALL_DIR").or_else(|| {
            var("XDG_DATA_HOME").or_else(|| home.as_ref().map(|h| h.join(".local/share"))).map(|d| d.join("uv/python"))
        }),
    ];
    for dir in caches.into_iter().flatten() {
        let _ = std::fs::create_dir_all(&dir);
        folders.push(dir);
    }
    if cfg!(target_os = "macos") {
        // macOS keeps each user's temporary files and caches in /private/var/folders, and its
        // own libraries write there whatever TMPDIR says.
        folders.extend(home.as_ref().map(|h| h.join("Library/Caches")));
        folders.push(PathBuf::from("/private/var/folders"));
    }
    // A tool folder the copy links to, unless it is the project itself, a folder above it or
    // its .git: writing there would be writing the project.
    let real_root = std::fs::canonicalize(root).ok();
    for l in linked.iter().filter(|l| **l != ".git") {
        let Ok(target) = std::fs::canonicalize(root.join(l)) else { continue };
        if real_root.as_ref().is_some_and(|r| r.starts_with(&target) || target.starts_with(r.join(".git"))) {
            continue;
        }
        folders.push(target);
    }
    let mut real: Vec<PathBuf> = folders.into_iter().filter_map(|f| std::fs::canonicalize(f).ok()).filter(|f| f.is_dir()).collect();
    real.sort();
    real.dedup();
    real
}

/// Words R, Python and their libraries use when a file can't be opened, made or written,
/// in English and Spanish, lowercased.
const REFUSED: &[&str] = &["denied", "denegado", "errno 13", "cannot open", "could not open", "can't open", "failed to open",
                           "cannot create", "could not create", "error creating", "no fue posible", "no se puede", "no se pudo"];
/// …and when it isn't there: a read of a missing file, not a write kept out.
const MISSING: &[&str] = &["no such file", "no existe", "does not exist", "not found", "errno 2]"];

/// The paths in `text` (a run's error, warnings and last lines) that the run tried to write
/// and containment kept it from. An absolute path in quotes, on a line that says a file
/// couldn't be opened, made or written (not that it isn't there), outside every folder in
/// `allowed`, and that you could write: the file, or the folder it would go in. Not from
/// the code a Python traceback quotes, nor from the call R puts before an error.
pub(crate) fn kept_out(text: &str, allowed: &[PathBuf]) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    let mut after_frame = false;
    for line in text.lines() {
        let quoted_code = after_frame;
        let t = line.trim_start();
        after_frame = t.starts_with("File \"") && t.contains("\", line ");
        if quoted_code {
            continue;
        }
        // "Error in file("/x/a.csv", "w") : cannot open the connection": the message.
        let message = match line.split_once(" : ") {
            Some((call, rest)) if call.starts_with("Error in ") || call.starts_with("Error en ") => rest,
            _ => line,
        };
        let lower = message.to_lowercase();
        if !REFUSED.iter().any(|w| lower.contains(w)) || MISSING.iter().any(|w| lower.contains(w)) {
            continue;
        }
        for quoted in quoted_paths(message) {
            let path = Path::new(&quoted);
            let Some(real) = real_place(path) else { continue };
            if !allowed.iter().any(|a| real.starts_with(a)) && crate::env::writable(&writes_to(path)) && !found.contains(&quoted) {
                found.push(quoted);
            }
        }
        if found.len() >= 5 {
            found.truncate(5);
            break;
        }
    }
    found
}

/// Where a write to `path` lands, by real paths: the file when it is there, else the folder
/// it would go in, which must be there.
fn real_place(path: &Path) -> Option<PathBuf> {
    std::fs::canonicalize(path).ok().or_else(|| std::fs::canonicalize(path.parent()?).ok())
}

/// What must be writable for a write to `path`: the file, when it is there, else its folder.
fn writes_to(path: &Path) -> PathBuf {
    if path.exists() { path.to_path_buf() } else { path.parent().map(Path::to_path_buf).unwrap_or_default() }
}

/// Absolute paths between quotes ('…', "…", ‘…’, “…”), as R's and Python's messages give them.
fn quoted_paths(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        let close = match c {
            '\'' => '\'',
            '"' => '"',
            '‘' => '’',
            '“' => '”',
            _ => continue,
        };
        let start = i + c.len_utf8();
        if !text[start..].starts_with('/') {
            continue;
        }
        if let Some(len) = text[start..].find(close) {
            let p = &text[start..start + len];
            if !p.contains('\n') && p.len() < 4096 {
                out.push(p.to_string());
            }
            while chars.peek().is_some_and(|(j, _)| *j < start + len + close.len_utf8()) {
                chars.next();
            }
        }
    }
    out
}

/// A Seatbelt profile that denies writing anywhere but beneath `allowed`.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn seatbelt_profile(allowed: &[PathBuf]) -> String {
    let quote = |p: &Path| p.to_string_lossy().replace('\\', "\\\\").replace('"', "\\\"");
    let any: Vec<String> = allowed.iter().map(|p| format!("(subpath \"{}\")", quote(p))).collect();
    format!("(version 1)\n(allow default)\n(deny file-write* (require-not (require-any {})))\n", any.join(" "))
}

fn not_contained_here() -> String {
    tr("this system can't keep a run inside its folders (Landlock on Linux, from kernel 6.2; sandbox-exec on macOS)",
       "este sistema no puede mantener una corrida dentro de sus carpetas (Landlock en Linux, desde el kernel 6.2; sandbox-exec en macOS)").into()
}

#[cfg(target_os = "linux")]
mod imp {
    use super::{Containment, Kept};
    use crate::i18n::tr;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::raw::{c_int, c_long};
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::process::CommandExt;
    use std::path::PathBuf;
    use std::process::Command;

    extern "C" {
        fn syscall(number: c_long, ...) -> c_long;
        fn prctl(option: c_int, ...) -> c_int;
    }

    // The same numbers on every architecture: they came after the tables were unified.
    const CREATE_RULESET: c_long = 444;
    const ADD_RULE: c_long = 445;
    const RESTRICT_SELF: c_long = 446;
    const CREATE_RULESET_VERSION: c_long = 1;
    const RULE_PATH_BENEATH: c_long = 1;
    const PR_SET_NO_NEW_PRIVS: c_int = 38;
    const O_PATH: i32 = 0o10_000_000;
    // What Landlock calls writing: a file's contents, and making, removing or renaming
    // anything (char devices, folders, files, sockets, fifos, block devices, links).
    const WRITE_FILE: u64 = 1 << 1;
    const REMOVE_DIR: u64 = 1 << 4;
    const REMOVE_FILE: u64 = 1 << 5;
    const MAKE: u64 = 0b111_1111 << 6;
    const REFER: u64 = 1 << 13; // moving or linking between folders (ABI 2)
    const TRUNCATE: u64 = 1 << 14; // emptying a file (ABI 3)

    #[repr(C, packed)]
    struct PathBeneath {
        allowed_access: u64,
        parent_fd: i32,
    }

    /// Landlock's ABI version, from 3, or why it isn't there: before 3, a run could still
    /// empty a file outside its folders (truncate), so it doesn't count as contained, and an
    /// agent's verification that overwrites a file still asks.
    fn abi() -> Result<c_long, String> {
        // SAFETY: asking for the version passes no memory.
        let v = unsafe { syscall(CREATE_RULESET, std::ptr::null::<u8>(), 0 as c_long, CREATE_RULESET_VERSION) };
        if v >= 3 {
            return Ok(v);
        }
        if v >= 1 {
            return Err(tr("this Linux kernel's Landlock can't keep a file from being emptied (6.2 or later can)",
                          "el Landlock de este kernel de Linux no impide vaciar un archivo (desde el 6.2 sí)").into());
        }
        Err(match std::io::Error::last_os_error().raw_os_error() {
            Some(38) => tr("this Linux kernel has no Landlock (6.2 or later has what Corral needs)", "este kernel de Linux no tiene Landlock (desde el 6.2 tiene lo que Corral necesita)").into(),
            Some(95) => tr("Landlock is turned off in this Linux kernel (lsm= at boot)", "Landlock está apagado en este kernel de Linux (lsm= al arrancar)").into(),
            _ => super::not_contained_here(),
        })
    }

    pub(super) fn available() -> Containment {
        abi().map(|_| "landlock")
    }

    pub(super) fn writes_only_in(cmd: &mut Command, allowed: &[PathBuf]) -> (Containment, Kept) {
        match ruleset(allowed) {
            Ok(fd) => {
                let raw = fd.as_raw_fd();
                // SAFETY: prctl and the Landlock call are async-signal-safe system calls, and
                // touch nothing of the parent; the ruleset's descriptor closes on exec.
                unsafe {
                    cmd.pre_exec(move || {
                        if prctl(PR_SET_NO_NEW_PRIVS, 1 as c_long, 0 as c_long, 0 as c_long, 0 as c_long) != 0
                            || syscall(RESTRICT_SELF, raw as c_long, 0 as c_long) != 0
                        {
                            return Err(std::io::Error::last_os_error());
                        }
                        Ok(())
                    });
                }
                (Ok("landlock"), Kept { _ruleset: Some(fd) })
            }
            Err(e) => (Err(e), Kept { _ruleset: None }),
        }
    }

    /// The ruleset: writing handled, and allowed beneath each folder in `allowed`.
    fn ruleset(allowed: &[PathBuf]) -> Result<OwnedFd, String> {
        abi()?;
        let handled = WRITE_FILE | REMOVE_DIR | REMOVE_FILE | MAKE | REFER | TRUNCATE;
        // SAFETY: the attribute is a u64 the kernel reads; the descriptor it returns is ours,
        // with close-on-exec set.
        let fd = unsafe { syscall(CREATE_RULESET, &handled as *const u64, 8 as c_long, 0 as c_long) };
        if fd < 0 {
            return Err(format!("Landlock: {}", std::io::Error::last_os_error()));
        }
        // SAFETY: a descriptor the kernel just gave us, owned by nothing else.
        let ruleset = unsafe { OwnedFd::from_raw_fd(fd as i32) };
        for dir in allowed {
            let Ok(f) = std::fs::OpenOptions::new().read(true).custom_flags(O_PATH).open(dir) else { continue };
            let rule = PathBeneath { allowed_access: handled, parent_fd: f.as_raw_fd() };
            // SAFETY: the rule is a packed struct the kernel reads; both descriptors are open.
            let r = unsafe { syscall(ADD_RULE, ruleset.as_raw_fd() as c_long, RULE_PATH_BENEATH, &rule as *const PathBeneath, 0 as c_long) };
            if r != 0 {
                return Err(format!("Landlock: {}: {}", dir.display(), std::io::Error::last_os_error()));
            }
        }
        Ok(ruleset)
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use super::{Containment, Kept};
    use crate::i18n::tr;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};

    const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";

    pub(super) fn available() -> Containment {
        if !Path::new(SANDBOX_EXEC).is_file() {
            return Err(super::not_contained_here());
        }
        // A process already in a sandbox (an agent's own, say) can't start another.
        let ok = Command::new(SANDBOX_EXEC).args(["-p", "(version 1)(allow default)", "/usr/bin/true"])
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success());
        if ok {
            Ok("seatbelt")
        } else {
            Err(tr("this process is already in a macOS sandbox, where sandbox-exec can't start another",
                   "este proceso ya está en un sandbox de macOS, donde sandbox-exec no puede abrir otro").into())
        }
    }

    pub(super) fn writes_only_in(cmd: &mut Command, allowed: &[PathBuf]) -> (Containment, Kept) {
        if let Err(e) = available() {
            return (Err(e), Kept {});
        }
        // The same program, arguments, environment and folder, run by sandbox-exec.
        let mut c = Command::new(SANDBOX_EXEC);
        c.arg("-p").arg(super::seatbelt_profile(allowed)).arg(cmd.get_program()).args(cmd.get_args());
        for (k, v) in cmd.get_envs() {
            match v {
                Some(v) => c.env(k, v),
                None => c.env_remove(k),
            };
        }
        if let Some(d) = cmd.get_current_dir() {
            c.current_dir(d);
        }
        *cmd = c;
        (Ok("seatbelt"), Kept {})
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
mod imp {
    use super::{Containment, Kept};
    use std::path::PathBuf;
    use std::process::Command;

    pub(super) fn available() -> Containment {
        Err(super::not_contained_here())
    }

    pub(super) fn writes_only_in(_cmd: &mut Command, _allowed: &[PathBuf]) -> (Containment, Kept) {
        (Err(super::not_contained_here()), Kept {})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoted_paths_are_found_as_r_and_python_give_them() {
        let r = "cannot open file '/home/u/OneDrive/out/t.csv': Permission denied";
        let r_fancy = "no fue posible abrir el archivo ‘/mnt/c/x y/t.png’: Permission denied";
        let py = "PermissionError: [Errno 13] Permission denied: '/data/out/py.txt'";
        let dq = "Error: \"/srv/a.xlsx\" and 'relative/no.csv'";
        assert_eq!(quoted_paths(r), ["/home/u/OneDrive/out/t.csv"]);
        assert_eq!(quoted_paths(r_fancy), ["/mnt/c/x y/t.png"]);
        assert_eq!(quoted_paths(py), ["/data/out/py.txt"]);
        assert_eq!(quoted_paths(dq), ["/srv/a.xlsx"]);
        assert!(quoted_paths("it's fine, isn't it").is_empty());
    }

    #[test]
    fn kept_out_names_only_paths_outside_what_was_allowed() {
        let base = crate::testdir::Gone::empty(std::env::temp_dir().join(format!("corral-contain-{}", std::process::id())));
        let (run, outside) = (base.0.join("run"), base.0.join("outside"));
        std::fs::create_dir_all(&run).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let allowed = vec![std::fs::canonicalize(&run).unwrap()];
        let (o, r) = (outside.display(), run.display());
        let text = format!("cannot open file '{o}/t.csv': Permission denied\ncannot open file '{r}/ok.csv': Permission denied\n\
                            cannot create dir '{o}/sub', reason 'Permission denied'\nError: Cannot open file for writing: * '{o}/t.csv'");
        assert_eq!(kept_out(&text, &allowed), [format!("{o}/t.csv"), format!("{o}/sub")]);
        // Not a write kept out: a file that isn't there, in a folder that isn't either, a
        // path the line doesn't say was refused, the code a traceback quotes, R's call.
        let not = format!("cannot open file '{o}/in.csv': No such file or directory\nPermission denied: '{o}/missing/a.csv'\n\
                           wrote '{o}/fine.csv'\n  File \"/x/a.py\", line 3, in <module>\n    open('{o}/py.txt', 'w')  # cannot open\n\
                           ModuleNotFoundError: No module named 'pandas'\nError in file(\"{o}/r.csv\", \"w\") : cannot open the connection");
        assert!(kept_out(&not, &allowed).is_empty(), "{:?}", kept_out(&not, &allowed));
        // A file you couldn't write anyway isn't containment's doing.
        assert!(kept_out("cannot open file '/proc/1/nothing': Permission denied", &allowed).is_empty());
    }

    #[test]
    fn the_seatbelt_profile_denies_writes_outside_the_folders() {
        let p = seatbelt_profile(&[PathBuf::from("/private/var/run-1"), PathBuf::from("/Users/a \"b\"/c")]);
        assert!(p.starts_with("(version 1)\n(allow default)\n"), "{p}");
        assert!(p.contains("(deny file-write* (require-not (require-any (subpath \"/private/var/run-1\") (subpath \"/Users/a \\\"b\\\"/c\"))))"), "{p}");
    }

    #[test]
    fn the_allowed_folders_are_real_and_leave_git_out() {
        let base = crate::testdir::Gone::empty(std::env::temp_dir().join(format!("corral-allowed-{}", std::process::id())));
        let (run, root) = (base.0.join("run"), base.0.join("project"));
        for d in [&run, &root.join(".git"), &root.join(".venv")] {
            std::fs::create_dir_all(d).unwrap();
        }
        // Links that would open the project: to itself, to the folder above it, into its .git.
        std::os::unix::fs::symlink(&root, root.join("venv")).unwrap();
        std::os::unix::fs::symlink(&base.0, root.join("renv")).unwrap();
        let allowed = verify_allowed(&[&run], &root, &[".git", "renv", ".venv", "venv"]);
        let real = |p: &Path| std::fs::canonicalize(p).unwrap();
        assert!(allowed.contains(&real(&run)) && allowed.contains(&real(&root.join(".venv"))), "{allowed:?}");
        assert!(!allowed.contains(&real(&root.join(".git"))) && !allowed.contains(&real(&root)) && !allowed.contains(&real(&base.0)), "{allowed:?}");
        std::fs::remove_file(root.join("venv")).unwrap();
        std::os::unix::fs::symlink(root.join(".git"), root.join("venv")).unwrap();
        assert!(!verify_allowed(&[&run], &root, &["venv"]).contains(&real(&root.join(".git"))));
        assert!(allowed.contains(&PathBuf::from("/dev")), "{allowed:?}");
    }

    /// uv's folders as uv names them with no config file; nothing from a uv that fails or
    /// names no full path.
    #[test]
    fn uv_s_folders_are_where_uv_says() {
        let base = crate::testdir::Gone::empty(std::env::temp_dir().join(format!("corral-uvdirs-{}", std::process::id())));
        let uv = base.0.join("uv");
        let cache = base.0.join("from-uv-toml");
        std::fs::write(&uv, format!("#!/bin/sh\n[ \"$1\" = cache ] && echo {}\n[ \"$1\" = python ] && echo relative\nexit 0\n", cache.display())).unwrap();
        std::fs::set_permissions(&uv, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        assert_eq!(uv_dirs(&uv, &base.0), (Some(cache.clone()), None));
        assert!(cache.is_dir());
        std::fs::write(&uv, "#!/bin/sh\necho /somewhere; exit 2\n").unwrap();
        assert_eq!(uv_dirs(&uv, &base.0), (None, None));
        // No config file counts: uv is asked with --no-config.
        std::fs::write(&uv, "#!/bin/sh\n[ \"$3\" = --no-config ] && echo /from-no-config\n").unwrap();
        assert_eq!(uv_dirs(&uv, &base.0).0, Some(PathBuf::from("/from-no-config")));
    }

    /// With Landlock (WSL 2 and current Linux kernels have it) or sandbox-exec (macOS), a
    /// contained child can write in the folder it was given and nowhere else.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_contained_child_writes_only_where_it_may() {
        let expected = match available() {
            Ok(how) => how,
            // On CI's Linux and macOS runners it must be there: a pass is then a real one.
            Err(why) if std::env::var_os("CI").is_some() => panic!("no containment on CI: {why}"),
            Err(_) => {
                eprintln!("no containment here: skipped");
                return;
            }
        };
        let base = crate::testdir::Gone::empty(std::env::temp_dir().join(format!("corral-landlock-{}", std::process::id())));
        let (inside, outside) = (base.0.join("inside"), base.0.join("outside"));
        std::fs::create_dir_all(&inside).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "echo a > \"$1/in.txt\"; echo b > \"$2/out.txt\" 2>/dev/null; true", "sh"]).arg(&inside).arg(&outside);
        let (how, kept) = writes_only_in(&mut cmd, &[std::fs::canonicalize(&inside).unwrap(), PathBuf::from("/dev")]);
        assert_eq!(how, Ok(expected));
        assert!(cmd.status().unwrap().success());
        drop(kept);
        assert!(inside.join("in.txt").is_file());
        assert!(!outside.join("out.txt").exists(), "a contained child wrote outside");
    }
}
