//! Live tests: a real herdr (headless), R with Ark, and Corral's console, used
//! the way agents use them. They need herdr, R, Ark (`corral ark --install`),
//! R's jsonlite and rlang, and uv for Python, so they are ignored unless you ask
//! for them (the Live tests workflow, .github/workflows/live.yml, sets all that up):
//!
//!     cargo test --release --test live -- --ignored --test-threads 1
//!
//! Each test starts its own herdr server, with its settings and Corral's state
//! in a folder under /tmp; your herdr, sessions and settings are not touched.
//! R's packages and Ark come from your user, as in a normal session.
//!
//! They run on Linux. On macOS the workflow runs the ones about what differs most there,
//! the copy `corral eval` leaves of itself and `corral run`; many of the others read /proc.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

mod common;
use common::field;

struct Live {
    dir: PathBuf,
    server: Child,
    console: String,
    /// The variables pane.
    vars: String,
    /// The agent's pane (a shell here).
    agent: String,
    workspace: String,
    /// More environment for herdr, and so for the consoles it starts.
    extra: Vec<(String, String)>,
    /// Started with start_traced: the setup's corral commands are followed by strace too.
    traced: bool,
}

impl Live {
    /// A herdr server, a workspace and a Corral layout with an R console, ready.
    fn start(name: &str) -> Live {
        Live::start_with(name, &[])
    }

    fn start_with(name: &str, extra: &[(&str, &str)]) -> Live {
        Live::start_full(name, extra, |_| {})
    }

    /// As start_with, with `setup` run in the project folder before the console opens.
    fn start_full(name: &str, extra: &[(&str, &str)], setup: impl FnOnce(&Path)) -> Live {
        Live::start_inner(name, extra, setup, false)
    }

    /// As start_with, with herdr's server, and so every console, pane and popup it starts,
    /// followed by strace for connections, into `strace-herdr.log` in the test's folder.
    fn start_traced(name: &str, extra: &[(&str, &str)]) -> Live {
        Live::start_inner(name, extra, |_| {}, true)
    }

    fn start_inner(name: &str, extra: &[(&str, &str)], setup: impl FnOnce(&Path), traced: bool) -> Live {
        // Under /tmp itself: herdr's socket path must stay short.
        let dir = PathBuf::from(format!("/tmp/corral-live-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for d in ["bin", "config/corral", "state", "proj"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        setup(&dir.join("proj"));
        std::os::unix::fs::symlink(corral_under_test(), dir.join("bin/corral")).unwrap();
        // The panes' shell: bash with its line editor, like a real terminal, but
        // without rc files, which could put an installed corral first on the PATH.
        let shell = dir.join("bin/shell");
        std::fs::write(&shell, "#!/bin/sh\nexec bash --norc --noprofile \"$@\"\n").unwrap();
        std::fs::set_permissions(&shell, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        // Agents run without asking: there is nobody to answer a popup here. No
        // check for new versions either: tests don't ask GitHub.
        std::fs::write(dir.join("config/corral/config.json"), r#"{"agents":"on","update_check":"off"}"#).unwrap();
        // herdr doesn't ask herdr.dev either, for new versions or agent-detection updates.
        std::fs::create_dir_all(dir.join("config/herdr")).unwrap();
        std::fs::write(dir.join("config/herdr/config.toml"), "[update]\nversion_check = false\nmanifest_check = false\n").unwrap();
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        std::fs::write(dir.join("Rprofile"), format!("if (interactive()) source(\"{}\")\n", repo.join("r/corral.R").display())).unwrap();

        let extra = extra.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let mut live = Live { server: spawn_placeholder(), dir, console: String::new(), vars: String::new(), agent: String::new(), workspace: String::new(), extra, traced };
        let mut server = if traced {
            let mut c = live.command("strace");
            c.args(STRACE).arg(live.dir.join("strace-herdr.log")).args(["herdr", "server"]);
            c
        } else {
            let mut c = live.command("herdr");
            c.arg("server");
            c
        };
        live.server = server.stdout(Stdio::null()).stderr(Stdio::null()).spawn()
            .expect("herdr (or strace) is not on the PATH");
        let socket = live.dir.join("config/herdr/herdr.sock");
        wait_for(Duration::from_secs(10), "herdr's socket", || socket.exists());

        let created = live.run("herdr", &["workspace", "create", "--cwd", live.dir.join("proj").to_str().unwrap()]);
        live.workspace = field(&created, "workspace_id").expect("no workspace");
        let out = live.setup_corral(&["layout", "--editor", ""]);
        assert!(out.status.success(), "corral layout: {}", String::from_utf8_lossy(&out.stderr));
        let layout = String::from_utf8_lossy(&out.stdout).into_owned();
        live.console = field(&layout, "console").unwrap_or_else(|| panic!("no console in {layout}"));
        live.vars = field(&layout, "vars").unwrap_or_default();
        live.agent = field(&layout, "agent").unwrap_or_default();
        wait_for(Duration::from_secs(60), "the R console", || live.setup_corral(&["eval", "--check"]).status.success());
        // The console in the pane must be the corral under test, not one installed elsewhere.
        let console = std::fs::canonicalize(program_of(parent_of(live.kernel_pid()))).unwrap();
        assert_eq!(console, std::fs::canonicalize(corral_under_test()).unwrap(), "the pane runs another corral");
        live
    }

    /// `corral ARGS` while the test starts: followed by strace too in a traced test,
    /// appending to strace-setup.log, which the test reads with the other strace-* logs.
    fn setup_corral(&self, args: &[&str]) -> Output {
        if !self.traced {
            return self.corral(args);
        }
        self.command("strace").arg("-A").args(STRACE).arg(self.dir.join("strace-setup.log")).arg("corral").args(args)
            .stdin(Stdio::null()).output().unwrap()
    }

    /// A command with this test's environment: its herdr, its settings and state.
    fn command(&self, program: &str) -> Command {
        let mut c = Command::new(program);
        // This build reads this tree's files (the plugin's actions, r/corral.R), also when
        // cargo put it inside another checkout (CARGO_TARGET_DIR), whose files it would
        // take; another version's binary (CORRAL_BENCH_BIN) keeps its own.
        if std::env::var_os("CORRAL_BENCH_BIN").is_none() {
            c.env("CORRAL_REPO", Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap());
        }
        let path = format!("{}:{}", self.dir.join("bin").display(), std::env::var("PATH").unwrap_or_default());
        c.current_dir(self.dir.join("proj"))
            .env("PATH", path)
            .env("XDG_CONFIG_HOME", self.dir.join("config"))
            .env("XDG_STATE_HOME", self.dir.join("state"))
            .env("R_PROFILE_USER", self.dir.join("Rprofile"))
            .env("HERDR_SOCKET_PATH", self.dir.join("config/herdr/herdr.sock"))
            .env("HERDR_WORKSPACE_ID", &self.workspace)
            .env("CORRAL_LANG", "en")
            .env("CORRAL_NO_TELEMETRY", "1")
            .env("CORRAL_AGENT", "")
            // Panes run bash without rc files, so they keep this PATH and run the
            // corral under test, not the one installed in ~/.local/bin.
            .env("SHELL", self.dir.join("bin/shell"))
            .env_remove("ENV")
            .envs(self.extra.iter().map(|(k, v)| (k.as_str(), v.as_str())))
            // Tests never reach Windows from WSL: no PowerShell raising or moving the
            // user's windows (a Mirador of theirs), no reading their clipboard.
            .env_remove("WSL_DISTRO_NAME")
            .env_remove("HERDR_ENV")
            .env_remove("HERDR_PANE_ID")
            .env_remove("HERDR_PLUGIN_CONTEXT_JSON")
            .env_remove("TMUX");
        c
    }

    fn corral(&self, args: &[&str]) -> Output {
        self.command("corral").args(args).output().unwrap()
    }

    /// Run and return what it printed; it must succeed.
    fn run(&self, program: &str, args: &[&str]) -> String {
        let out = self.command(program).args(args).output().unwrap();
        assert!(out.status.success(), "{program} {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    /// `corral eval ARGS`: exit code and output.
    /// `corral send`, as the editor's keys run it: from a pane that isn't an agent's
    /// (here the console's own). From an agent, send refuses.
    fn send(&self, args: &[&str]) -> Output {
        let mut all = vec!["send"];
        all.extend_from_slice(args);
        self.command("corral").env("HERDR_PANE_ID", &self.console).args(&all).stdin(Stdio::null()).output().unwrap()
    }

    fn eval(&self, args: &[&str]) -> (i32, String) {
        let mut all = vec!["eval"];
        all.extend_from_slice(args);
        let out = self.corral(&all);
        let text = String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
        (out.status.code().unwrap_or(-1), text)
    }

    /// R code that keeps the console busy until `release(name)`, and marks when it
    /// starts, for `wait_held`. Tests hold R this way, not with Sys.sleep(): R counts a
    /// sleep in wall-clock time, so a clock stepped ahead (WSL steps it a second or two
    /// every half minute or so) ends it early, and a request meant to outlast another,
    /// or a timeout, doesn't.
    fn hold(&self, name: &str) -> String {
        let gate = self.dir.join(name);
        format!(r#"invisible(file.create("{0}.held")); while (!file.exists("{0}.go")) Sys.sleep(0.02)"#, gate.display())
    }

    fn wait_held(&self, name: &str) {
        let held = self.dir.join(format!("{name}.held"));
        wait_for(Duration::from_secs(20), "the held request", || held.exists());
    }

    fn release(&self, name: &str) {
        std::fs::write(self.dir.join(format!("{name}.go")), "").unwrap();
    }

    /// Whether `n` requests are in the queue of the console in `lang` within 20 s. Each
    /// `corral eval` opens its console's lock file (eval/.lock in the session's folder)
    /// before it waits for its turn and keeps it open until it ends, so the processes that
    /// have it open are the ones running or waiting. That shows a request got to the queue,
    /// not that the lock keeps it out: a_request_keeps_its_turn_while_the_user_decides
    /// checks that. False rather than a panic, so a held request can be let go first.
    fn wait_queue(&self, lang: &str, n: usize) -> bool {
        let Some(lock) = self.session_dir(lang).and_then(|d| d.canonicalize().ok()).map(|d| d.join("eval/.lock")) else {
            return false;
        };
        let in_queue = || {
            let Ok(procs) = std::fs::read_dir("/proc") else { return 0 };
            procs.flatten()
                .filter(|p| p.file_name().to_str().is_some_and(|s| s.bytes().all(|b| b.is_ascii_digit())))
                .filter(|p| std::fs::read_dir(p.path().join("fd")).into_iter().flatten().flatten()
                    .filter_map(|fd| std::fs::read_link(fd.path()).ok())
                    .any(|f| f == lock))
                .count()
        };
        let end = Instant::now() + Duration::from_secs(20);
        while in_queue() < n {
            if Instant::now() > end {
                return false;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        true
    }

    /// The folder of the live session in `lang`; None while there is none.
    fn session_dir(&self, lang: &str) -> Option<PathBuf> {
        let sessions = self.dir.join("state/corral/sessions");
        std::fs::read_dir(&sessions).ok()?.flatten().map(|d| d.path()).find(|d| {
            std::fs::read_to_string(d.join("meta.json")).is_ok_and(|m| {
                field(&m, "lang").unwrap_or_else(|| "r".into()) == lang
                    && field(&m, "pid").and_then(|p| p.parse::<i64>().ok()).is_some_and(alive)
            })
        })
    }

    /// The process and pane of the live session in `lang` (R's is Ark), from
    /// its meta.json; None while there is none.
    fn session(&self, lang: &str) -> Option<(i64, String)> {
        let sessions = self.dir.join("state/corral/sessions");
        std::fs::read_dir(&sessions).ok()?.flatten()
            .filter_map(|d| std::fs::read_to_string(d.path().join("meta.json")).ok())
            .filter(|m| field(m, "lang").unwrap_or_else(|| "r".into()) == lang)
            .filter_map(|m| Some((field(&m, "pid")?.parse::<i64>().ok()?, field(&m, "pane_id")?)))
            .find(|(p, _)| alive(*p))
    }

    /// Corral's settings for this test.
    fn config(&self, json: &str) {
        std::fs::write(self.dir.join("config/corral/config.json"), json).unwrap();
    }

    /// The settings in `json`, with a review's test's fake reviewer (reviewer.sh in the
    /// test's folder) as the reviewer: corral config review_agent, as you would set it.
    fn config_reviewed(&self, json: &str) {
        let fake = self.dir.join("reviewer.sh");
        self.config(&json.replacen('{', &format!("{{\"review_agent\":\"sh {}\",", fake.display()), 1));
    }

    /// The live session's checkpoint folder, and its index once written.
    fn checkpoint(&self, lang: &str) -> (PathBuf, String) {
        let sessions = self.dir.join("state/corral/sessions");
        let id = std::fs::read_dir(&sessions).unwrap().flatten()
            .filter_map(|d| std::fs::read_to_string(d.path().join("meta.json")).ok())
            .filter(|m| field(m, "lang").unwrap_or_else(|| "r".into()) == lang)
            .filter(|m| field(m, "pid").and_then(|p| p.parse::<i64>().ok()).is_some_and(alive))
            .find_map(|m| field(&m, "id")).expect("no live session");
        let prefix = if lang == "python" { "py" } else { "r" };
        let dir = self.dir.join("state/corral/checkpoints").join(format!("{prefix}-{id}"));
        let index = std::fs::read_to_string(dir.join("index.json")).unwrap_or_default();
        (dir, index)
    }

    /// Wait until the checkpoint holds every one of `names`.
    fn wait_checkpoint(&self, lang: &str, names: &[&str]) {
        wait_for(Duration::from_secs(30), "the checkpoint", || {
            let index: String = self.checkpoint(lang).1.split_whitespace().collect();
            names.iter().all(|n| index.contains(&format!("\"{n}\":{{")))
        });
    }

    /// Link Corral's herdr plugin, for the popups that ask the user. Its actions and popups
    /// run `../rs/target/release/corral` from its folder; when the corral under test is
    /// somewhere else (cargo's CARGO_TARGET_DIR, CORRAL_BENCH_BIN), that path holds another
    /// corral or none, so herdr gets a copy of the manifest, in the test's folder, that
    /// names the corral under test.
    fn link_plugin(&self) {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let bin = corral_under_test();
        let plugin = if std::fs::canonicalize(repo.join("rs/target/release/corral")).is_ok_and(|p| p == bin) {
            repo.join("herdr")
        } else {
            let manifest = std::fs::read_to_string(repo.join("herdr/herdr-plugin.toml")).unwrap();
            let copy = self.dir.join("plugin");
            std::fs::create_dir_all(&copy).unwrap();
            std::fs::write(copy.join("herdr-plugin.toml"),
                           manifest.replace(r#""../rs/target/release/corral""#, &format!("{:?}", bin.display().to_string()))).unwrap();
            copy
        };
        self.run("herdr", &["plugin", "link", plugin.to_str().unwrap()]);
    }

    /// How many of this test's processes run `corral NAME`, its popups among them; another
    /// herdr's, the user's or another test's, don't count.
    fn running(&self, name: &str) -> usize {
        let Ok(procs) = std::fs::read_dir("/proc") else { return 0 };
        procs.flatten().filter_map(|e| e.file_name().to_str()?.parse::<i64>().ok())
            .filter(|&pid| self.ours(pid))
            .filter(|pid| std::fs::read(format!("/proc/{pid}/cmdline")).is_ok_and(|c| {
                let mut args = c.split(|b| *b == 0);
                args.next().is_some_and(|a| a.ends_with(b"corral")) && args.next() == Some(name.as_bytes())
            }))
            .count()
    }

    /// The popups saying why an action couldn't be done (`corral _problem`) open in this
    /// test: each one's pid, title and text, as herdr gave them to it.
    fn problems(&self) -> Vec<(i64, String, String)> {
        let Ok(procs) = std::fs::read_dir("/proc") else { return Vec::new() };
        procs.flatten().filter_map(|e| e.file_name().to_str()?.parse::<i64>().ok())
            .filter(|&pid| self.ours(pid))
            .filter(|pid| std::fs::read(format!("/proc/{pid}/cmdline")).is_ok_and(|c| {
                let mut args = c.split(|b| *b == 0);
                args.next().is_some_and(|a| a.ends_with(b"corral")) && args.next() == Some(b"_problem".as_slice())
            }))
            .map(|pid| {
                let env = std::fs::read(format!("/proc/{pid}/environ")).unwrap_or_default();
                let var = |name: &str| env.split(|b| *b == 0).find_map(|v| v.strip_prefix(format!("{name}=").as_bytes()))
                    .map(|v| String::from_utf8_lossy(v).into_owned()).unwrap_or_default();
                (pid, var("CORRAL_PROBLEM_TITLE"), var("CORRAL_PROBLEM_TEXT"))
            })
            .collect()
    }

    /// Wait for a popup's request (approve or review) newer than `seen`, and answer it
    /// as the popup would: the decision file next to it.
    fn answer_popup(&self, seen: &[PathBuf], word: &str) -> String {
        let found = self.wait_popup(seen);
        let request = std::fs::read_to_string(&found).unwrap();
        let decision = field(&request, "decision").expect("no decision file");
        std::fs::write(decision, word).unwrap();
        request
    }

    /// Wait for a popup's request not answered yet, newer than `seen`.
    fn wait_popup(&self, seen: &[PathBuf]) -> PathBuf {
        let dirs = [self.dir.join("state/corral/requests")];
        let mut found = None;
        wait_for(Duration::from_secs(20), "a popup's request", || {
            let mut all: Vec<PathBuf> = dirs.iter().chain(
                std::fs::read_dir(self.dir.join("state/corral/sessions")).into_iter().flatten().flatten().map(|d| d.path().join("eval")).collect::<Vec<_>>().iter())
                .flat_map(|d| std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path()))
                .filter(|p| [".approve.json", ".review.json", ".setting.json"].iter().any(|k| p.to_string_lossy().ends_with(k)))
                .filter(|p| !seen.contains(p))
                // Not one answered already: its decision file is there.
                .filter(|p| std::fs::read_to_string(p).ok().and_then(|r| field(&r, "decision")).is_some_and(|d| !Path::new(&d).exists()))
                .collect();
            all.sort();
            found = all.pop();
            found.is_some()
        });
        found.unwrap()
    }

    /// Mirador for this test (no browser): its port and token.
    fn mirador(&self) -> (u16, String) {
        self.run("corral", &["mirador", "--url"]);
        let info = std::fs::read_to_string(self.dir.join("state/corral/mirador.json")).unwrap_or_default();
        (field(&info, "port").and_then(|p| p.parse().ok()).expect("no Mirador port"), field(&info, "token").expect("no Mirador token"))
    }

    /// The id of the live session in `lang`, as Mirador and the checkpoints name it.
    fn session_id(&self, lang: &str) -> String {
        let (dir, _) = self.checkpoint(lang);
        let name = dir.file_name().unwrap().to_string_lossy().to_string();
        name.split_once('-').map(|(_, id)| id.to_string()).unwrap_or(name)
    }

    fn kernel_pid(&self) -> i64 {
        self.session("r").expect("no live R session").0
    }

    /// What the pane shows.
    /// What the agent pane's border says (its title, which the variables pane keeps).
    fn agent_title(&self) -> String {
        field(&self.run("herdr", &["pane", "get", &self.agent]), "title").unwrap_or_default()
    }

    /// Wait until the agent pane's border says `text`.
    fn wait_title(&self, text: &str) {
        let mut seen = String::new();
        wait_for(Duration::from_secs(15), &format!("{text:?} in the agent's border"), || {
            seen = self.agent_title();
            seen.contains(text)
        });
    }

    fn screen(&self, pane: &str) -> String {
        self.run("herdr", &["pane", "read", pane])
    }

    /// Wait until the pane shows every one of `texts`, wherever it wrapped them: a
    /// console's notices can show up a moment after the request that follows them.
    fn wait_screen(&self, pane: &str, texts: &[&str]) {
        let squeeze = |s: &str| s.split_whitespace().collect::<String>();
        let end = Instant::now() + Duration::from_secs(15);
        loop {
            let screen = self.screen(pane);
            if texts.iter().all(|t| squeeze(&screen).contains(&squeeze(t))) {
                return;
            }
            assert!(Instant::now() < end, "the pane doesn't show {texts:?}; it shows:\n{screen}");
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    /// Whether a process runs with this test's state (XDG_STATE_HOME inside its folder),
    /// and so was started by it or by its herdr.
    fn ours(&self, pid: i64) -> bool {
        use std::os::unix::ffi::OsStrExt;
        std::fs::read(format!("/proc/{pid}/environ")).is_ok_and(|env| {
            env.split(|b| *b == 0).filter_map(|v| v.strip_prefix(b"XDG_STATE_HOME="))
                .any(|v| Path::new(std::ffi::OsStr::from_bytes(v)).starts_with(&self.dir))
        })
    }

    /// The processes still running with this test's state, and so started by it: their
    /// pids and command lines.
    fn leftovers(&self) -> Vec<(i64, String)> {
        if !cfg!(target_os = "linux") {
            // -E puts a process's environment after its command line. macOS doesn't show it
            // for its own programs (/bin/sleep): one of those left behind isn't seen.
            let mark = format!(" XDG_STATE_HOME={}/", self.dir.display());
            return said_by("ps", &["-axEww", "-o", "pid=,stat=,command="]).lines()
                .filter(|l| l.contains(&mark))
                .filter_map(|l| {
                    let (pid, rest) = l.trim_start().split_once(' ')?;
                    let (stat, command) = rest.trim_start().split_once(' ')?;
                    (!stat.starts_with('Z')).then_some((pid.parse().ok()?, command.trim().chars().take(120).collect()))
                })
                .collect();
        }
        let Ok(procs) = std::fs::read_dir("/proc") else { return Vec::new() };
        procs.flatten().filter_map(|e| e.file_name().to_str()?.parse::<i64>().ok())
            .filter(|&pid| alive(pid) && self.ours(pid))
            .map(|pid| (pid, String::from_utf8_lossy(&std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default()).replace('\0', " ").trim().to_string()))
            .collect()
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        // A test that drew plots started Mirador for its session; it outlives herdr.
        let _ = self.corral(&["mirador", "--stop"]);
        let _ = self.command("herdr").args(["server", "stop"]).output();
        let _ = self.server.kill();
        let _ = self.server.wait();
        // `--stop` only finds the Mirador that mirador.json names by then. The first plot
        // starts it from a detached `corral _plot-ready` (Python's in a session of its
        // own, so it outlives herdr), which can bring it up after that: tests that end
        // right after their first plot left Miradors running. So whatever still runs with
        // this test's state goes; nothing else is touched.
        let end = Instant::now() + Duration::from_secs(10);
        let mut left = self.leftovers();
        while !left.is_empty() && Instant::now() < end {
            let _ = Command::new("kill").arg("-9").args(left.iter().map(|(pid, _)| pid.to_string())).stderr(Stdio::null()).status();
            std::thread::sleep(Duration::from_millis(100));
            left = self.leftovers();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
        // Not while a failed test unwinds: a second panic would abort the whole run.
        if !std::thread::panicking() {
            assert!(left.is_empty(), "these outlived the test: {left:?}");
        }
    }
}

/// What a program prints, empty when it fails: `ps` and `lsof`, which say on macOS what
/// /proc says on Linux.
fn said_by(program: &str, args: &[&str]) -> String {
    Command::new(program).args(args).stderr(Stdio::null()).output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
}

/// The process that started `pid`.
fn parent_of(pid: i64) -> i64 {
    let ppid = said_by("ps", &["-o", "ppid=", "-p", &pid.to_string()]);
    ppid.trim().parse().unwrap_or_else(|_| panic!("no parent for {pid}: {ppid:?}"))
}

/// The program `pid` runs, by its file.
fn program_of(pid: i64) -> PathBuf {
    if cfg!(target_os = "linux") {
        return format!("/proc/{pid}/exe").into();
    }
    // The first of the files mapped as its code is the program itself.
    let mapped = said_by("lsof", &["-a", "-p", &pid.to_string(), "-d", "txt", "-Fn"]);
    mapped.lines().find_map(|l| l.strip_prefix('n')).unwrap_or_else(|| panic!("no program for {pid}: {mapped:?}")).into()
}

/// Running, and not a zombie.
fn alive(pid: i64) -> bool {
    if !cfg!(target_os = "linux") {
        let stat = said_by("ps", &["-o", "stat=", "-p", &pid.to_string()]);
        return !stat.trim().is_empty() && !stat.trim().starts_with('Z');
    }
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .is_ok_and(|s| s.rsplit_once(')').is_some_and(|(_, rest)| !rest.trim_start().starts_with(['Z', 'X'])))
}

/// Kill a process as a crash would, and wait until it is gone: a request sent
/// right after the signal could still reach it.
/// GET `path` from Mirador on 127.0.0.1:`port`: the status line and the body.
fn mirador_get(port: u16, path: &str) -> (String, Vec<u8>) {
    use std::io::{Read, Write};
    let mut c = std::net::TcpStream::connect(("127.0.0.1", port)).expect("Mirador isn't listening");
    write!(c, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n").unwrap();
    let mut all = Vec::new();
    c.read_to_end(&mut all).unwrap();
    let split = all.windows(4).position(|w| w == b"\r\n\r\n").map(|i| i + 4).unwrap_or(all.len());
    let head = String::from_utf8_lossy(&all[..split]).to_string();
    (head.lines().next().unwrap_or("").to_string(), all[split..].to_vec())
}

/// POST a JSON `body` to Mirador on 127.0.0.1:`port`: the status line.
fn mirador_post(port: u16, path: &str, body: &str) -> String {
    use std::io::{Read, Write};
    let mut c = std::net::TcpStream::connect(("127.0.0.1", port)).expect("Mirador isn't listening");
    write!(c, "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
    let mut all = String::new();
    c.read_to_string(&mut all).unwrap();
    all.lines().next().unwrap_or("").to_string()
}

/// How many files with this extension a folder holds.
fn count(dir: &Path, ext: &str) -> usize {
    std::fs::read_dir(dir).map(|d| d.flatten().filter(|e| e.path().extension().is_some_and(|x| x == ext)).count()).unwrap_or(0)
}

fn crash(pid: i64) {
    Command::new("kill").args(["-9", &pid.to_string()]).status().unwrap();
    wait_for(Duration::from_secs(10), "the killed process to end", || !alive(pid));
}

/// A child that is already done, until the real server starts.
fn spawn_placeholder() -> Child {
    Command::new("true").spawn().unwrap()
}

/// The corral the tests run: this build, or CORRAL_BENCH_BIN (another version's binary,
/// for latency_cost_report to compare against).
fn corral_under_test() -> PathBuf {
    // Absolute, so the symlink in a test's bin folder points at it whatever folder that is.
    std::env::var_os("CORRAL_BENCH_BIN").map(|p| std::fs::canonicalize(&p).unwrap_or_else(|e| panic!("CORRAL_BENCH_BIN {p:?}: {e}")))
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_corral")))
}


fn wait_for(limit: Duration, what: &str, mut ready: impl FnMut() -> bool) {
    let end = Instant::now() + limit;
    while !ready() {
        assert!(Instant::now() < end, "{what} wasn't ready after {limit:?}");
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// Two agents asking at once take turns: the second waits in the console's queue
/// while the first runs, and each gets only its own output, whole.
#[test]
#[ignore]
fn two_agents_take_turns() {
    let live = Live::start("turns");
    let a_code = format!(r#"cat("A1\n"); {}; cat("A2\n")"#, live.hold("a"));
    let (a, b, queued, waited) = std::thread::scope(|s| {
        let a = s.spawn(|| live.eval(&[&a_code]));
        live.wait_held("a");
        let b = s.spawn(|| live.eval(&[r#"cat("B1\n"); cat("B2\n")"#]));
        // B in the queue behind A, and a second later still there (B alone takes a few
        // milliseconds): it waited for its turn, not just started late.
        let queued = live.wait_queue("r", 2);
        if queued {
            std::thread::sleep(Duration::from_secs(1));
        }
        let waited = !b.is_finished();
        live.release("a");
        (a.join().unwrap(), b.join().unwrap(), queued, waited)
    });
    assert!(queued, "B never got in the console's queue: {}", b.1);
    assert!(waited, "B didn't wait for A: {}", b.1);
    assert_eq!(a.0, 0, "{}", a.1);
    assert_eq!(b.0, 0, "{}", b.1);
    assert!(a.1.contains("A1\nA2") && !a.1.contains("B1") && !a.1.contains("B2"), "A got: {}", a.1);
    assert!(b.1.contains("B1\nB2") && !b.1.contains("A1") && !b.1.contains("A2"), "B got: {}", b.1);
}

/// A request keeps its turn while the user decides whether it runs. The console is free
/// then (R waits at its prompt), so the queue's lock is all that keeps a second agent's
/// request from getting through, to ask or to run, before the first is done. With busy
/// R, waiting for the prompt holds the second one too, and a lock that doesn't keep it
/// out (shared, or its answer not checked) goes unseen.
#[test]
#[ignore]
fn a_request_keeps_its_turn_while_the_user_decides() {
    let live = Live::start("lock");
    live.link_plugin();
    live.config(r#"{"agents":"ask","update_check":"off"}"#);
    let asked = || -> usize {
        std::fs::read_dir(live.dir.join("state/corral/sessions")).into_iter().flatten().flatten()
            .flat_map(|d| std::fs::read_dir(d.path().join("eval")).into_iter().flatten().flatten())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".approve.json"))
            .count()
    };
    let (a, b, queued, asked_early) = std::thread::scope(|s| {
        let a = s.spawn(|| live.eval(&[r#"cat("A", "ran\n")"#]));
        let first = live.wait_popup(&[]); // A has its turn, and waits for the user
        let b = s.spawn(|| live.eval(&[r#"cat("B", "ran\n")"#]));
        // B in the queue, and a second later it still hasn't asked.
        let queued = live.wait_queue("r", 2);
        if queued {
            std::thread::sleep(Duration::from_secs(1));
        }
        let asked_early = asked() > 1;
        // Both answered whatever happened, so neither waits out its approval.
        let decision = field(&std::fs::read_to_string(&first).unwrap(), "decision").unwrap();
        std::fs::write(decision, "run").unwrap();
        let a = a.join().unwrap();
        live.answer_popup(&[first], "run");
        (a, b.join().unwrap(), queued, asked_early)
    });
    assert!(queued, "B never got in the console's queue: {}", b.1);
    assert!(!asked_early, "B asked for approval while A still had its turn");
    assert_eq!(a.0, 0, "{}", a.1);
    assert!(a.1.contains("A ran"), "A got: {}", a.1);
    assert_eq!(b.0, 0, "{}", b.1);
    assert!(b.1.contains("B ran"), "B got: {}", b.1);
}

/// The balanced profile asks only for what is high risk: everyday code, a query, a new
/// file and a script of the project that only analyses run without asking, and the audit
/// log notes what they did; changing a file that was there before the session waits for
/// approval, says why, runs on yes, and `a` allows it for the rest of the session;
/// deleting a file still asks, refused it doesn't run. `a` on reading a credential
/// stops asking about the same one, and a new one asks, naming only it.
#[test]
#[ignore]
fn the_balanced_profile_asks_only_for_risky_requests() {
    // Files of the project from before the session, and a script that only analyses.
    let live = Live::start_full("balanced", &[], |proj| {
        let hour_ago = std::time::SystemTime::now() - Duration::from_secs(3600);
        for name in ["raw.csv", "raw2.csv", "raw3.csv", "raw4.csv"] {
            std::fs::write(proj.join(name), "a\n1\n").unwrap();
            std::fs::File::options().write(true).open(proj.join(name)).unwrap().set_modified(hour_ago).unwrap();
        }
        std::fs::write(proj.join("clean.R"), "d <- data.frame(x = c(3, 1, NA))\nd <- na.omit(d)\ncat('clean rows', nrow(d), '\\n')\n").unwrap();
    });
    let proj = live.dir.join("proj");
    live.link_plugin();
    live.config(r#"{"agents":"balanced","update_check":"off"}"#);
    // Runs without a popup, or the test fails instead of waiting for one.
    let unasked = |code: &str| {
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        std::thread::scope(|s| {
            s.spawn(|| done_tx.send(live.eval(&[code])).unwrap());
            done_rx.recv_timeout(Duration::from_secs(30)).unwrap_or_else(|_| {
                live.answer_popup(&[], "refuse");
                panic!("this asked, and shouldn't have: {code}")
            })
        })
    };
    // Everyday analysis and a query: no popup, they just run.
    let (code, text) = unasked("x <- c(3, 1, 2); cat('sorted', sort(x), '\\n')");
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("sorted 1 2 3"), "{text}");
    let (code, text) = live.eval(&["--lang", "sql", "SELECT 6 * 7 AS answer"]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("42"), "{text}");
    // A new file, and a script of the project that only analyses: no popup either.
    let (code, text) = unasked(&format!("write.csv(data.frame(a = 1), \"{}\")", proj.join("new.csv").display()));
    assert_eq!(code, 0, "{text}");
    assert!(proj.join("new.csv").exists());
    let (code, text) = unasked("source(\"clean.R\")");
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("clean rows 2"), "{text}");
    // Changing a file from before the session asks, says why, and runs on yes.
    let overwrite = |name: &str| format!("write.csv(data.frame(b = 2), \"{}\")", proj.join(name).display());
    let ((code, text), request) = std::thread::scope(|s| {
        let asking = s.spawn(|| live.eval(&[&overwrite("raw.csv")]));
        let request = live.answer_popup(&[], "run");
        (asking.join().unwrap(), request)
    });
    assert_eq!(code, 0, "{text}");
    assert!(request.contains("before this session") && request.contains("raw.csv"), "{request}");
    assert!(std::fs::read_to_string(proj.join("raw.csv")).unwrap().contains("\"b\""), "the approved write didn't run");
    assert!(request.contains("\"allow\":\"overwriting files\""), "the popup should offer `a` for it: {request}");
    // `a` on the popup: it runs, and overwriting stops asking for the rest of the session.
    let ((code, text), request) = std::thread::scope(|s| {
        let asking = s.spawn(|| live.eval(&[&overwrite("raw2.csv")]));
        let request = live.answer_popup(&[], "run-session");
        (asking.join().unwrap(), request)
    });
    assert_eq!(code, 0, "{text}");
    assert!(request.contains("\"allow\":\"overwriting files\""), "the popup didn't offer `a`: {request}");
    let (code, text) = unasked(&overwrite("raw3.csv"));
    assert_eq!(code, 0, "{text}");
    let profile = live.run("corral", &["profile", "--json"]);
    assert!(profile.contains("\"session_allows\":[\"files\"]"), "{profile}");
    // Deleting one still asks, without `a`: refused, nothing runs.
    let kept = live.dir.join("kept.txt");
    std::fs::write(&kept, "keep me").unwrap();
    let delete = format!("unlink(\"{}\")", kept.display());
    let ((code, text), request) = std::thread::scope(|s| {
        let asking = s.spawn(|| live.eval(&[&delete]));
        let request = live.answer_popup(&[], "refuse");
        (asking.join().unwrap(), request)
    });
    assert_eq!(code, 3, "{text}");
    assert!(kept.exists(), "a refused request ran");
    assert!(request.contains("deletes files") && !request.contains("\"allow\""), "{request}");
    // corral profile --forget: overwriting asks again.
    live.run("corral", &["profile", "--forget"]);
    let (code, text) = std::thread::scope(|s| {
        let asking = s.spawn(|| live.eval(&[&overwrite("raw4.csv")]));
        live.answer_popup(&[], "run");
        asking.join().unwrap()
    });
    assert_eq!(code, 0, "{text}");
    // The audit log: an empty risk for what ran unasked, with what it noted, the reason
    // for what asked, what the user allowed for the session and what ran because of it.
    let audit = std::fs::read_to_string(live.dir.join("state/corral/audit.jsonl")).unwrap();
    let lines: Vec<&str> = audit.lines().filter(|l| l.contains("\"access\":\"balanced\"")).collect();
    assert!(lines.iter().any(|l| l.contains("sort(x)") && l.contains("\"risk\":[]") && l.contains("\"session\":")), "{audit}");
    assert!(lines.iter().any(|l| l.contains("new.csv") && l.contains("\"risk\":[]") && l.contains("\"noted\":[\"writes files: write.csv\"]")), "{audit}");
    assert!(lines.iter().any(|l| l.contains("clean.R") && l.contains("\"noted\":") && l.contains("na.omit (clean.R)")), "{audit}");
    assert!(lines.iter().any(|l| l.contains("raw.csv") && l.contains("\"decision\":\"ran\"") && l.contains("\"asked\":true")), "{audit}");
    assert!(lines.iter().any(|l| l.contains("raw2.csv") && l.contains("\"granted\":[\"files\"]")), "{audit}");
    assert!(lines.iter().any(|l| l.contains("raw3.csv") && l.contains("\"allowed\":[\"files\"]") && !l.contains("\"asked\"")), "{audit}");
    assert!(lines.iter().any(|l| l.contains("unlink") && l.contains("\"decision\":\"refused\"")), "{audit}");
    // What ran without asking, as it was noted, to read afterwards.
    let noted = live.run("corral", &["audit", "--noted"]);
    assert!(noted.contains("What agents did without asking in this R session"), "{noted}");
    assert!(noted.contains("writes files: write.csv") && noted.contains("na.omit (clean.R)") && noted.contains("› source(\"clean.R\")"), "{noted}");
    assert!(!noted.contains("unlink"), "a request you were asked about isn't in --noted: {noted}");
    // The digest of the session: what ran unasked, your decisions, what you allowed.
    let summary = live.run("corral", &["audit", "--summary"]);
    assert!(summary.contains("What agents did in this R session"), "{summary}");
    assert!(summary.contains("9 requests") && summary.contains("3 approved by you") && summary.contains("1 refused"), "{summary}");
    assert!(summary.contains("You allowed for the rest of the session") && summary.contains("overwriting files"), "{summary}");
    assert!(summary.contains("refused      deletes files: unlink"), "{summary}");
    // Credentials, thing by thing: `a` on one stops asking about the same, and something
    // new asks, naming only it.
    let token = r#"cat("token", nchar(Sys.getenv("CORRAL_TEST_TOKEN")), "\n")"#;
    let ((code, text), request) = std::thread::scope(|s| {
        let asking = s.spawn(|| live.eval(&[token]));
        let request = live.answer_popup(&[], "run-session");
        (asking.join().unwrap(), request)
    });
    assert_eq!(code, 0, "{text}");
    assert!(request.contains(r#""allow":"$CORRAL_TEST_TOKEN""#) && request.contains(r#""yes_keeps":true"#), "the popup should name it: {request}");
    let (code, text) = unasked(r#"k <- Sys.getenv("CORRAL_TEST_TOKEN", unset = ""); cat("same", nchar(k), "\n")"#);
    assert_eq!(code, 0, "{text}");
    let ((code, text), request) = std::thread::scope(|s| {
        let asking = s.spawn(|| live.eval(&[r#"cat("key", nchar(Sys.getenv("OTHER_API_KEY")), "\n")"#]));
        let request = live.answer_popup(&[], "refuse");
        (asking.join().unwrap(), request)
    });
    assert_eq!(code, 3, "another variable ran without asking: {text}");
    assert!(request.contains("$OTHER_API_KEY"), "{request}");
    let ((code, text), request) = std::thread::scope(|s| {
        let asking = s.spawn(|| live.eval(&[r#"cat(file.exists(".env"), nchar(Sys.getenv("CORRAL_TEST_TOKEN")), "\n")"#]));
        let request = live.answer_popup(&[], "run");
        (asking.join().unwrap(), request)
    });
    assert_eq!(code, 0, "{text}");
    assert!(request.contains(r#""why":["reads credentials or secret files: .env"]"#), "only what is new should ask: {request}");
    let profile = live.run("corral", &["profile", "--json"]);
    assert!(profile.contains(r#""session_allows":["secrets: $CORRAL_TEST_TOKEN"]"#), "{profile}");
    let audit = std::fs::read_to_string(live.dir.join("state/corral/audit.jsonl")).unwrap();
    assert!(audit.lines().any(|l| l.contains("CORRAL_TEST_TOKEN") && l.contains(r#""granted":["secrets: $CORRAL_TEST_TOKEN"]"#)), "{audit}");
    assert!(audit.lines().any(|l| l.contains("same") && l.contains(r#""allowed":["secrets: $CORRAL_TEST_TOKEN"]"#) && !l.contains("\"asked\"")),
            "{audit}");
    // A function of the console's, loaded there before (typed, as you would): a request that
    // uses it is judged by its code as the console has it, whatever its name, and asks for
    // what it does; `a` stops asking about it.
    live.run("herdr", &["pane", "send-text", &live.console, r#"leer_clave <- function() nchar(Sys.getenv("DB_PASSWORD"))"#]);
    live.run("herdr", &["pane", "send-keys", &live.console, "enter"]);
    let functions = || std::fs::read_dir(live.dir.join("state/corral/sessions")).unwrap().flatten()
        .filter_map(|e| std::fs::read_to_string(e.path().join("functions.json")).ok()).collect::<String>();
    let written = (0..100).any(|_| {
        std::thread::sleep(Duration::from_millis(100));
        functions().contains("leer_clave")
    });
    assert!(written, "the console didn't write its function: {}", functions());
    let ((code, text), request) = std::thread::scope(|s| {
        let asking = s.spawn(|| live.eval(&["cat('largo', leer_clave(), '\\n')"]));
        let request = live.answer_popup(&[], "run-session");
        (asking.join().unwrap(), request)
    });
    assert_eq!(code, 0, "{text}");
    assert!(request.contains("reads credentials or secret files: $DB_PASSWORD (leer_clave())"), "{request}");
    let (code, text) = unasked("cat('otra vez', leer_clave(), '\\n')");
    assert_eq!(code, 0, "{text}");
    // `a` on what a script of helpers does holds for the function it leaves in the console,
    // and no longer once the console has another by that name.
    std::fs::write(proj.join("helpers.R"), "refresh_cache <- function() { # another program's\n  system2('true') |> sum()\n}\n").unwrap();
    let ((code, text), request) = std::thread::scope(|s| {
        let asking = s.spawn(|| live.eval(&["source('helpers.R'); cat('cargada', refresh_cache(), '\\n')"]));
        let request = live.answer_popup(&[], "run-session");
        (asking.join().unwrap(), request)
    });
    assert_eq!(code, 0, "{text}");
    assert!(request.contains("system2 (helpers.R)"), "{request}");
    let (code, text) = unasked("cat('directa', refresh_cache(), '\\n')");
    assert_eq!(code, 0, "{text}");
    let audit = std::fs::read_to_string(live.dir.join("state/corral/audit.jsonl")).unwrap();
    assert!(audit.lines().any(|l| l.contains("'directa'") && l.contains(r#""allowed":["system: system2 (helpers.R)"]"#) && !l.contains("\"asked\"")),
            "{audit}");
    live.run("herdr", &["pane", "send-text", &live.console, r#"refresh_cache <- function() system2("false")"#]);
    live.run("herdr", &["pane", "send-keys", &live.console, "enter"]);
    let written = (0..100).any(|_| {
        std::thread::sleep(Duration::from_millis(100));
        functions().contains("false")
    });
    assert!(written, "the console didn't write its function: {}", functions());
    let ((code, text), request) = std::thread::scope(|s| {
        let asking = s.spawn(|| live.eval(&["cat('otra', refresh_cache(), '\\n')"]));
        let request = live.answer_popup(&[], "refuse");
        (asking.join().unwrap(), request)
    });
    assert_eq!(code, 3, "it ran without asking: {text}");
    assert!(request.contains("system2 (refresh_cache())"), "{request}");
    // A function you load while a request waits for the console (a long cell of yours):
    // the request, judged before it existed, is judged again with it before it runs.
    live.run("herdr", &["pane", "send-text", &live.console, r#"{ Sys.sleep(3); otra_clave <- function() nchar(Sys.getenv("OTHER_PASSWORD")) }"#]);
    live.run("herdr", &["pane", "send-keys", &live.console, "enter"]);
    std::thread::sleep(Duration::from_millis(500));
    let ((code, text), request) = std::thread::scope(|s| {
        let asking = s.spawn(|| live.eval(&["cat('tarde', otra_clave(), '\\n')"]));
        let request = live.answer_popup(&[], "refuse");
        (asking.join().unwrap(), request)
    });
    assert_eq!(code, 3, "it ran without asking: {text}");
    assert!(request.contains("$OTHER_PASSWORD (otra_clave())"), "{request}");
    // Settings that can't be read (cut short by a full disk, say) fail closed: even
    // everyday code asks, as it did before balanced was the default.
    std::fs::write(live.dir.join("config/corral/config.json"), r#"{"agents":"bal"#).unwrap();
    let (code, text) = std::thread::scope(|s| {
        let asking = s.spawn(|| live.eval(&["y <- 2"]));
        live.answer_popup(&[], "refuse");
        asking.join().unwrap()
    });
    assert_eq!(code, 3, "everyday code ran without asking under unreadable settings: {text}");
    // Saving another setting over them keeps a copy of the unreadable file and agents at ask.
    live.run("corral", &["config", "language", "en"]);
    let saved = std::fs::read_to_string(live.dir.join("config/corral/config.json")).unwrap();
    assert!(saved.contains("\"agents\": \"ask\"") && saved.contains("\"language\": \"en\"") && !saved.contains("_unreadable"), "{saved}");
    let kept = std::fs::read_dir(live.dir.join("config/corral")).unwrap().flatten()
        .any(|e| e.file_name().to_string_lossy().starts_with("config.json.unreadable-"));
    assert!(kept, "the unreadable settings weren't kept beside the new ones");
}

/// The agent pane's border names the profile in effect, the console's language and the
/// folder (the variables pane keeps it), and follows a profile change at once: from the
/// palette or `corral profile`, with nothing run in the console in between. The variables
/// pane's own header no longer repeats them.
#[test]
#[ignore]
fn the_agent_border_follows_a_profile_change_at_once() {
    let live = Live::start("paneprofile");
    // The language joins once the console's session is known.
    live.wait_title("profile: open · R ");
    let title = live.agent_title();
    let proj = live.dir.join("proj").canonicalize().unwrap();
    assert!(title.starts_with("profile: open · R ") && title.ends_with(proj.to_str().unwrap()), "{title}");
    let header = live.screen(&live.vars);
    assert!(header.contains("Variables") && !header.contains("profile:"), "{header}");
    for (name, shown) in [("balanced", "profile: balanced"), ("standard", "profile: standard"), ("balanced", "profile: balanced")] {
        live.config(&format!(r#"{{"agents":"{}","update_check":"off"}}"#, if name == "balanced" { "balanced" } else { "ask" }));
        let start = Instant::now();
        live.wait_title(shown);
        assert!(start.elapsed() < Duration::from_secs(3), "the border took {:?} to show {shown}", start.elapsed());
    }
    // Without an agent pane to put them in, they come back to the variables pane's header.
    let layout = live.dir.join("state/corral/layout.json");
    let saved = std::fs::read_to_string(&layout).unwrap();
    assert!(saved.contains("\"agent_pane\""), "{saved}");
    std::fs::write(&layout, saved.replace("\"agent_pane\"", "\"agent_pane_gone\"")).unwrap();
    live.wait_screen(&live.vars, &["profile: balanced"]);
}

/// The script pane's border shows the git branch of the project's folder (the variables
/// pane keeps it), follows a branch changed from elsewhere within seconds, and gives the
/// pane its name back outside a repository.
#[test]
#[ignore]
fn the_script_border_shows_the_git_branch() {
    let live = Live::start("scriptbranch");
    let proj = live.dir.join("proj").canonicalize().unwrap();
    let git = |args: &[&str]| {
        let ok = Command::new("git").args(["-c", "user.name=t", "-c", "user.email=t@t"]).args(args).current_dir(&proj)
            .stdout(Stdio::null()).status().unwrap().success();
        assert!(ok, "git {args:?}");
    };
    git(&["init", "-q", "-b", "analysis"]);
    git(&["commit", "-q", "--allow-empty", "-m", "start"]);
    let split = live.run("herdr", &["pane", "split", &live.console, "--direction", "down", "--cwd", proj.to_str().unwrap()]);
    let pane = field(&split, "pane_id").unwrap_or_else(|| panic!("no pane in {split}"));
    live.run("herdr", &["pane", "rename", &pane, "corral:script"]);
    let title = || field(&live.run("herdr", &["pane", "get", &pane]), "title").unwrap_or_default();
    wait_for(Duration::from_secs(15), "the branch in the script's border", || title() == "script · branch: analysis");
    git(&["checkout", "-q", "-b", "fix/joins"]);
    let start = Instant::now();
    wait_for(Duration::from_secs(15), "the new branch in the script's border", || title() == "script · branch: fix/joins");
    assert!(start.elapsed() < Duration::from_secs(3), "the border took {:?}", start.elapsed());
    // A key held in the variables pane (an arrow's repeat) doesn't hold the border back.
    let holding = std::sync::atomic::AtomicBool::new(true);
    // The keys stop on their own after 30 s too, so a panic below ends the test.
    let started = Instant::now();
    std::thread::scope(|s| {
        s.spawn(|| {
            while holding.load(std::sync::atomic::Ordering::Relaxed) && started.elapsed() < Duration::from_secs(30) {
                live.run("herdr", &["pane", "send-keys", &live.vars, "down"]);
                std::thread::sleep(Duration::from_millis(100));
            }
        });
        std::thread::sleep(Duration::from_secs(2));
        git(&["checkout", "-q", "-b", "held"]);
        let start = Instant::now();
        let mut shown = false;
        while !shown && start.elapsed() < Duration::from_secs(10) {
            shown = title() == "script · branch: held";
            std::thread::sleep(Duration::from_millis(100));
        }
        let took = start.elapsed();
        // Let the keys stop before asserting, so a failure ends the test instead of hanging it.
        holding.store(false, std::sync::atomic::Ordering::Relaxed);
        assert!(shown && took < Duration::from_secs(3), "with a key held, the border showed the branch: {shown}, after {took:?}");
    });
    git(&["checkout", "-q", "--detach"]);
    wait_for(Duration::from_secs(15), "no branch in the script's border", || title().starts_with("script · no branch, at commit "));
    std::fs::remove_dir_all(proj.join(".git")).unwrap();
    wait_for(Duration::from_secs(15), "the pane's name back", || title().is_empty());
}

/// The editor Corral runs: its own copy of Fresh when it's there, else the one on the PATH.
fn fresh_under_test() -> String {
    let data = std::env::var("XDG_DATA_HOME").map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".local/share"));
    let own = data.join("corral/tools/bin/fresh");
    if own.is_file() { own.display().to_string() } else { "fresh".into() }
}

/// Quarto's preview: `corral preview FILE` opens a tab named quarto where Quarto runs
/// (here a stand-in that prints Quarto's line with the address and serves on the socket
/// Corral's script names), and the browser opens on Corral's door to it, which lets in only
/// the token, then its cookie. The same document again only opens the browser again;
/// another one takes the tab's place; without a file it previews what the editor shows;
/// --stop closes it. A Quarto older than 1.9 is told to update; one that doesn't come to
/// the socket is stopped.
#[test]
#[ignore]
fn quarto_preview_runs_in_a_tab_of_its_own() {
    let dir = PathBuf::from(format!("/tmp/corral-live-preview-{}", std::process::id()));
    let opener = dir.join("bin/opener");
    let run = dir.join("run");
    let live = Live::start_full("preview", &[("CORRAL_BROWSER", opener.to_str().unwrap()), ("XDG_RUNTIME_DIR", run.to_str().unwrap())], |proj| {
        let bin = proj.parent().unwrap().join("bin");
        let script = |name: &str, body: &str| {
            std::fs::write(bin.join(name), body).unwrap();
            std::fs::set_permissions(bin.join(name), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        };
        // Quarto's own lines, on stderr, colors and all; then it serves, as a preview does,
        // on Corral's socket. A Quarto older than 1.9 doesn't know --preload; one whose
        // server doesn't come to the socket (tcp.qmd) only waits.
        script("quarto", concat!(
            "#!/bin/sh\nprintf '%s\\nQUARTO_R=%s\\nDENO=%s\\nSOCKET=%s\\n' \"$*\" \"$QUARTO_R\" \"$QUARTO_DENO_EXTRA_OPTIONS\" \"$CORRAL_PREVIEW_SOCKET\" > \"$(dirname \"$0\")/../quarto-args\"\n",
            "case \"$*\" in *broken.qmd*) printf 'ERROR: broken\\n' >&2; exit 1 ;; esac\n",
            "case \"$*\" in *old.qmd*) printf \"error: unexpected argument '%s' found\\n\" \"$QUARTO_DENO_EXTRA_OPTIONS\" >&2; exit 1 ;; esac\n",
            "printf 'Output created: report.html\\n\\n\\033[32mWatching files for changes\\033[39m\\n' >&2\n",
            "case \"$*\" in *tcp.qmd*) printf 'Browse at http://localhost:4321/\\n' >&2; exec sleep 300 ;; esac\n",
            "exec python3 -I \"$(dirname \"$0\")/quarto.py\"\n"));
        std::fs::write(bin.join("quarto.py"), QUARTO_ON_A_SOCKET).unwrap();
        // The browser: it only writes down the address.
        script("opener", "#!/bin/sh\nprintf '%s\\n' \"$1\" >> \"$(dirname \"$0\")/../opened\"\n");
        std::fs::write(proj.join("report.qmd"), "---\ntitle: Report\n---\n\n```{r}\nx <- 1\n```\n").unwrap();
        std::fs::write(proj.join("other.qmd"), "---\ntitle: Other\n---\n").unwrap();
        std::fs::write(proj.join("broken.qmd"), "---\ntitle: Broken\n---\n").unwrap();
        std::fs::write(proj.join("old.qmd"), "---\ntitle: Old\n---\n").unwrap();
        std::fs::write(proj.join("tcp.qmd"), "---\ntitle: TCP\n---\n").unwrap();
        let run = proj.parent().unwrap().join("run");
        std::fs::create_dir_all(&run).unwrap();
        std::fs::set_permissions(&run, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    });
    let opened = || std::fs::read_to_string(live.dir.join("opened")).unwrap_or_default();
    let quarto_tabs = || live.run("herdr", &["tab", "list", "--workspace", &live.workspace]).matches("\"label\":\"quarto\"").count();
    let entry = || std::fs::read_to_string(live.dir.join("state/corral/previews.json")).unwrap_or_default();

    let out = live.corral(&["preview", "report.qmd"]);
    assert!(out.status.success(), "corral preview: {}", String::from_utf8_lossy(&out.stderr));
    assert!(String::from_utf8_lossy(&out.stdout).contains("starts in the quarto tab"), "{}", String::from_utf8_lossy(&out.stdout));
    // The browser gets the door's address, with its token, from a page only you can read.
    wait_for(Duration::from_secs(30), "the browser on the preview's address", || opened().contains("127.0.0.1-"));
    assert_eq!(quarto_tabs(), 1);
    let args = std::fs::read_to_string(live.dir.join("quarto-args")).unwrap();
    let report = live.dir.join("proj/report.qmd");
    assert!(args.starts_with(&format!("preview {} --no-browser --no-watch-inputs\n", report.display())), "{args}");
    // Quarto's Deno loads Corral's script, which puts its server on a socket in a folder
    // only you can open.
    let folder = PathBuf::from(field(&entry(), "folder").unwrap_or_else(|| panic!("no folder in {}", entry())));
    assert!(folder.starts_with(live.dir.join("state/corral")), "{}", folder.display());
    assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&folder).unwrap().permissions()) & 0o777, 0o700);
    assert!(args.contains(&format!("DENO=--preload={}\n", folder.join("preview.js").display())), "{args}");
    assert!(args.contains(&format!("SOCKET={}\n", folder.join("quarto.sock").display())), "{args}");
    assert!(std::fs::read_to_string(folder.join("preview.js")).unwrap().contains("Deno.serve"));
    let (port, token) = door_of(&field(&entry(), "url").unwrap_or_else(|| panic!("no url in {}", entry())));
    // Quarto's messages show in the tab, its address replaced by the door's, without the token.
    let pane = entry().split("\"pane\":\"").nth(1).and_then(|r| r.split('"').next()).map(String::from)
        .unwrap_or_else(|| panic!("no pane in {}", entry()));
    live.wait_screen(&pane, &["Watching files for changes", &format!("Browse at http://127.0.0.1:{port}/?token=…")]);
    assert!(!live.screen(&pane).contains("localhost:4321") && !live.screen(&pane).contains(&token));

    // Through the door: nothing without the token; the token gives its cookie and the
    // page; another name for 127.0.0.1 (DNS rebinding) gets nothing, cookie or not.
    let cookie = format!("Cookie: corral-preview-{port}={token}");
    assert!(door_get(port, "/", &[]).starts_with("HTTP/1.1 403"));
    assert!(door_get(port, "/quarto-render/", &[]).starts_with("HTTP/1.1 403"));
    let welcome = door_get(port, &format!("/?token={token}"), &[]);
    assert!(welcome.starts_with("HTTP/1.1 200") && welcome.contains(&format!("Set-Cookie: corral-preview-{port}={token}; Path=/; HttpOnly; SameSite=Strict")), "{welcome}");
    let page = door_get(port, "/", &[&cookie]);
    assert!(page.split_whitespace().nth(1) == Some("200") && page.ends_with("page /"), "{page}");
    assert!(door_get(port, "/", &[&cookie, "Host: evil.example:80"]).starts_with("HTTP/1.1 403"));
    let requests = std::fs::read_to_string(live.dir.join("requests")).unwrap();
    assert_eq!(requests.matches("GET ").count(), 1, "{requests}");
    assert!(!requests.contains(&token), "Quarto got the token: {requests}");

    // The same document: the browser again, the same tab; the address said without its token.
    let out = live.corral(&["preview", "report.qmd"]);
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(said.contains(&format!("the preview of report.qmd: http://127.0.0.1:{port}/?token=…")) && !said.contains(&token), "{said}");
    wait_for(Duration::from_secs(10), "the browser again", || opened().lines().count() == 2);
    assert_eq!(quarto_tabs(), 1);

    // Another document takes the tab's place: one preview per workspace. The folder of
    // the one before goes.
    live.corral(&["preview", "other.qmd"]);
    wait_for(Duration::from_secs(30), "the other document's preview", || opened().lines().count() == 3);
    assert!(std::fs::read_to_string(live.dir.join("quarto-args")).unwrap().contains("other.qmd"));
    assert_eq!(quarto_tabs(), 1);
    assert!(!folder.exists(), "{} stayed", folder.display());
    let folder = PathBuf::from(field(&entry(), "folder").unwrap());

    // Without a file: what the script editor shows, here its draft, which isn't a document.
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    std::fs::create_dir_all(live.dir.join("config/fresh/plugins")).unwrap();
    std::fs::copy(repo.join("fresh/config.json"), live.dir.join("config/fresh/config.json")).unwrap();
    std::fs::copy(repo.join("fresh/plugins/corral.ts"), live.dir.join("config/fresh/plugins/corral.ts")).unwrap();
    let out = live.corral(&["script", "--editor", &fresh_under_test()]);
    assert!(out.status.success(), "corral script: {}", String::from_utf8_lossy(&out.stderr));
    let mut said = String::new();
    wait_for(Duration::from_secs(30), "the editor's answer", || {
        said = String::from_utf8_lossy(&live.corral(&["preview"]).stderr).into_owned();
        said.contains("isn't a document Quarto renders")
    });
    assert!(said.contains("draft.R"), "{said}");

    let out = live.corral(&["preview", "--stop"]);
    assert!(String::from_utf8_lossy(&out.stdout).contains("Quarto's preview stopped"), "{}", String::from_utf8_lossy(&out.stdout));
    assert_eq!(quarto_tabs(), 0);
    assert!(!entry().contains(&live.workspace), "{}", entry());
    assert!(!folder.exists(), "{} stayed", folder.display());
    let out = live.corral(&["preview", "--stop"]);
    assert!(String::from_utf8_lossy(&out.stdout).contains("no Quarto preview runs"), "{}", String::from_utf8_lossy(&out.stdout));

    // Closing Corral stops it too: the preview is Corral's.
    live.corral(&["preview", "report.qmd"]);
    wait_for(Duration::from_secs(30), "the preview again", || opened().lines().count() == 4);
    let out = live.corral(&["close"]);
    assert!(String::from_utf8_lossy(&out.stdout).contains("Quarto's preview stopped"), "{}", String::from_utf8_lossy(&out.stdout));
    assert_eq!(quarto_tabs(), 0);

    // A render that fails: Quarto's error stays in its tab, and nothing previews.
    live.corral(&["preview", "broken.qmd"]);
    wait_for(Duration::from_secs(30), "the failed preview noted as over", || entry().contains(&live.workspace) && !entry().contains("broken.qmd"));
    let pane = entry().split("\"pane\":\"").nth(1).and_then(|r| r.split('"').next()).map(String::from).unwrap();
    live.wait_screen(&pane, &["ERROR: broken", "preview ended (exit status: 1)"]);

    // A Quarto older than 1.9 doesn't know the option that loads Corral's script: it is
    // told to update, and nothing previews.
    live.corral(&["preview", "old.qmd"]);
    wait_for(Duration::from_secs(30), "the old Quarto's preview noted as over", || entry().contains(&live.workspace) && !entry().contains("old.qmd"));
    let pane = entry().split("\"pane\":\"").nth(1).and_then(|r| r.split('"').next()).map(String::from).unwrap();
    live.wait_screen(&pane, &["older than 1.9", "update Quarto"]);

    // A Quarto whose server doesn't come to the socket (it would be on a port): stopped,
    // and the tab says why. Corral gives it ten seconds.
    live.corral(&["preview", "tcp.qmd"]);
    wait_for(Duration::from_secs(40), "the preview that didn't come to the socket, stopped", || entry().contains(&live.workspace) && !entry().contains("tcp.qmd"));
    let pane = entry().split("\"pane\":\"").nth(1).and_then(|r| r.split('"').next()).map(String::from).unwrap();
    live.wait_screen(&pane, &["didn't open on Corral's private socket"]);
    assert!(!live.screen(&pane).contains("localhost:4321"));
    assert_eq!(opened().lines().count(), 4, "{}", opened());

    // The next preview takes that tab's place; with no layout open, closing Corral stops it.
    live.corral(&["preview", "report.qmd"]);
    wait_for(Duration::from_secs(30), "the preview once more", || opened().lines().count() == 5);
    assert_eq!(quarto_tabs(), 1);
    let out = live.corral(&["close"]);
    assert!(String::from_utf8_lossy(&out.stdout).contains("Quarto's preview stopped"), "{}", String::from_utf8_lossy(&out.stdout));
    assert_eq!(quarto_tabs(), 0);
}

/// Quarto's own preview (1.9 or later; without it the test says so and passes), as
/// `corral _preview` runs it: Quarto listens on Corral's socket and on no port, so no port
/// in its range (3000 to 8000) serves the document; only the door does, and only to the
/// token, then its cookie, under the door's own name. A save renders it again (Corral asks
/// on the socket), and the page's WebSocket gets through. Stopped, its folder goes.
#[test]
#[ignore]
fn quarto_preview_is_private_with_quartos_own_server() {
    use std::io::{Read, Write};
    let version = Command::new("quarto").arg("--version").output().ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
    let numbers: Vec<u32> = version.split('.').filter_map(|n| n.parse().ok()).collect();
    if numbers.len() < 2 || (numbers[0], numbers[1]) < (1, 9) {
        eprintln!("skipped: this needs Quarto 1.9 or later (found {version:?})");
        return;
    }
    let dir = PathBuf::from(format!("/tmp/corral-live-quarto-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("doc")).unwrap();
    let marker = format!("corral-marker-{}", std::process::id());
    let doc = dir.join("doc/report.qmd");
    std::fs::write(&doc, format!("---\ntitle: Report\n---\n\nFirst {marker}.\n")).unwrap();
    let opener = dir.join("opener");
    std::fs::write(&opener, format!("#!/bin/sh\nprintf '%s\\n' \"$1\" >> {}\n", dir.join("opened").display())).unwrap();
    std::fs::set_permissions(&opener, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let mut preview = Command::new(corral_under_test());
    preview.args(["_preview", doc.to_str().unwrap()]).current_dir(dir.join("doc"))
        .env("XDG_STATE_HOME", dir.join("state")).env("CORRAL_BROWSER", &opener).env("CORRAL_LANG", "en")
        .env("CORRAL_NO_TELEMETRY", "1").env("CORRAL_AGENT", "")
        .env_remove("HERDR_ENV").env_remove("HERDR_PANE_ID").env_remove("HERDR_WORKSPACE_ID").env_remove("HERDR_PLUGIN_CONTEXT_JSON")
        .env_remove("WSL_DISTRO_NAME")
        .stdin(Stdio::null()).stdout(std::fs::File::create(dir.join("tab")).unwrap()).stderr(std::fs::File::create(dir.join("tab-err")).unwrap());
    // A group of its own, as a tab's job is: Ctrl+C (SIGINT to the group) stops it at the end.
    std::os::unix::process::CommandExt::process_group(&mut preview, 0);
    // Stopped and its folder removed however the test ends, a failed assertion included.
    let mut preview = Preview { child: preview.spawn().unwrap(), dir: dir.clone() };
    let state = dir.join("state/corral");
    let page_file = || std::fs::read_dir(state.join("open")).ok()
        .and_then(|d| d.flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|x| x == "html")));
    wait_for(Duration::from_secs(120), "the browser on the preview", || page_file().is_some());
    let page = std::fs::read_to_string(page_file().unwrap()).unwrap();
    let url = page.split('"').find(|p| p.starts_with("http://127.0.0.1:")).unwrap_or_else(|| panic!("no address in {page}")).to_string();
    let (port, token) = door_of(&url);
    let cookie = format!("Cookie: corral-preview-{port}={token}");

    // Quarto is on its socket, in a folder only you can open.
    let folders: Vec<PathBuf> = std::fs::read_dir(&state).unwrap().flatten().map(|e| e.path())
        .filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("quarto-"))).collect();
    assert_eq!(folders.len(), 1, "{folders:?}");
    assert!(std::os::unix::net::UnixStream::connect(folders[0].join("quarto.sock")).is_ok());
    // No port in Quarto's range serves the document.
    for p in 3000..=8000u16 {
        let Ok(mut c) = std::net::TcpStream::connect_timeout(&(std::net::Ipv4Addr::LOCALHOST, p).into(), Duration::from_millis(200)) else { continue };
        let _ = c.set_read_timeout(Some(Duration::from_secs(2)));
        let _ = write!(c, "GET / HTTP/1.1\r\nHost: localhost:{p}\r\nConnection: close\r\n\r\n");
        let mut answer = Vec::new();
        let _ = c.read_to_end(&mut answer);
        assert!(!String::from_utf8_lossy(&answer).contains(&marker), "port {p} serves the document");
    }
    // Only the door does, and only to the token or its cookie, under its own name.
    assert!(door_get(port, "/", &[]).starts_with("HTTP/1.1 403"));
    assert!(door_get(port, "/quarto-render/", &[]).starts_with("HTTP/1.1 403"));
    assert!(door_get(port, "/", &[&cookie, &format!("Host: evil.example:{port}")]).starts_with("HTTP/1.1 403"));
    assert!(door_get(port, "/", &[&cookie, "Origin: https://evil.example"]).starts_with("HTTP/1.1 403"));
    assert!(door_get(port, &format!("/?token={token}"), &[]).contains(&format!("Set-Cookie: corral-preview-{port}={token};")));
    let first = door_get(port, "/", &[&cookie]);
    assert!(first.starts_with("HTTP/1.1 200") && first.contains(&format!("First {marker}")), "{first}");

    // The page's WebSocket, which reloads it, gets through.
    let mut ws = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    ws.set_read_timeout(Some(DOOR_TIME)).unwrap();
    ws.set_write_timeout(Some(DOOR_TIME)).unwrap();
    write!(ws, "GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
               Sec-WebSocket-Version: 13\r\nOrigin: http://127.0.0.1:{port}\r\n{cookie}\r\n\r\n").unwrap();
    let mut head = [0u8; 64];
    let n = ws.read(&mut head).unwrap();
    assert!(String::from_utf8_lossy(&head[..n]).starts_with("HTTP/1.1 101"), "{}", String::from_utf8_lossy(&head[..n]));

    // A save: Corral asks Quarto, on the socket, to render it again.
    std::fs::write(&doc, format!("---\ntitle: Report\n---\n\nSecond {marker}.\n")).unwrap();
    wait_for(Duration::from_secs(60), "the render after the save", || door_get(port, "/", &[&cookie]).contains(&format!("Second {marker}")));

    // Ctrl+C: Quarto ends, and its folder goes. Quarto exits with 1 on SIGINT, and the tab
    // still says it ended as asked, with no exit status.
    preview.interrupt();
    wait_for(Duration::from_secs(30), "the preview to end", || preview.child.try_wait().ok().flatten().is_some());
    let ended = preview.child.wait().unwrap();
    assert!(!folders[0].exists(), "{} stayed", folders[0].display());
    let tab = std::fs::read_to_string(dir.join("tab")).unwrap();
    let said = std::fs::read_to_string(dir.join("tab-err")).unwrap();
    assert!(tab.contains(&format!("Browse at http://127.0.0.1:{port}/?token=…")) && !tab.contains(&token), "{tab}");
    assert!(tab.contains("Quarto's preview ended; corral preview"), "{tab}\n{said}");
    assert!(!tab.contains("exit status") && !said.contains("exit status"), "{tab}\n{said}");
    assert!(ended.success(), "{ended}\n{said}");
}

/// `corral _preview` in a process group of its own, and the folder it works in: dropped,
/// the group is stopped (Ctrl+C first, then killed), the preview collected and the folder
/// removed, so a failed assertion leaves no Quarto running.
struct Preview {
    child: std::process::Child,
    dir: PathBuf,
}

impl Preview {
    /// Ctrl+C, as a tab's: SIGINT to the whole group.
    fn interrupt(&self) {
        let _ = Command::new("kill").args(["-INT", "--", &format!("-{}", self.child.id())]).status();
    }
}

impl Drop for Preview {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            self.interrupt();
            let until = std::time::Instant::now() + Duration::from_secs(10);
            while matches!(self.child.try_wait(), Ok(None)) && std::time::Instant::now() < until {
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        // Whatever of the group is left (Quarto's Deno, after an ended launcher) is killed.
        let _ = Command::new("kill").args(["-KILL", "--", &format!("-{}", self.child.id())])
            .stderr(Stdio::null()).status();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// How long the tests wait on the door for an answer, so a stalled one fails the test
/// instead of hanging it.
const DOOR_TIME: Duration = Duration::from_secs(30);

/// A stand-in for Quarto's preview server where Corral's script puts it: HTTP on the
/// Unix socket CORRAL_PREVIEW_SOCKET names. Each request's path goes in `renders` and the
/// whole request in `requests`, next to its folder; it answers with "page PATH".
const QUARTO_ON_A_SOCKET: &str = concat!(
    "import http.server, os, socketserver, sys\n",
    "here = os.path.dirname(os.path.abspath(sys.argv[0]))\n",
    "class H(http.server.BaseHTTPRequestHandler):\n",
    "    def do_GET(self):\n",
    "        with open(os.path.join(here, '..', 'renders'), 'a') as f:\n",
    "            f.write(self.path + '\\n')\n",
    "        with open(os.path.join(here, '..', 'requests'), 'a') as f:\n",
    "            f.write(self.requestline + '\\n' + str(self.headers))\n",
    "        body = ('page ' + self.path).encode()\n",
    "        self.send_response(200)\n",
    "        self.send_header('Content-Length', str(len(body)))\n",
    "        self.end_headers()\n",
    "        self.wfile.write(body)\n",
    "    def log_message(self, *args):\n",
    "        pass\n",
    "class S(socketserver.ThreadingMixIn, socketserver.UnixStreamServer):\n",
    "    daemon_threads = True\n",
    "s = S(os.environ['CORRAL_PREVIEW_SOCKET'], H)\n",
    "sys.stderr.write('\\033[32mBrowse at \\033[39m\\033[4m\\033[32mhttp://localhost:4321/\\033[39m\\033[24m\\n')\n",
    "sys.stderr.flush()\n",
    "s.serve_forever()\n");

/// The port and the token of the door's address (http://127.0.0.1:PORT/?token=TOKEN).
fn door_of(url: &str) -> (u16, String) {
    let rest = url.strip_prefix("http://127.0.0.1:").unwrap_or_else(|| panic!("not the door's address: {url}"));
    let port = rest.split('/').next().unwrap().parse().unwrap();
    let token = rest.split("token=").nth(1).unwrap_or_else(|| panic!("no token in {url}")).to_string();
    (port, token)
}

/// GET `path` from the door on 127.0.0.1:`port`, with `extra` headers (a Host among them
/// takes the place of the door's own): the whole answer, head and body.
fn door_get(port: u16, path: &str, extra: &[&str]) -> String {
    use std::io::{Read, Write};
    let mut c = std::net::TcpStream::connect(("127.0.0.1", port)).expect("the door isn't open");
    c.set_read_timeout(Some(DOOR_TIME)).unwrap();
    c.set_write_timeout(Some(DOOR_TIME)).unwrap();
    let host = if extra.iter().any(|h| h.starts_with("Host:")) { String::new() } else { format!("Host: 127.0.0.1:{port}\r\n") };
    let extra: String = extra.iter().map(|h| format!("{h}\r\n")).collect();
    write!(c, "GET {path} HTTP/1.1\r\n{host}{extra}Connection: close\r\n\r\n").unwrap();
    let mut all = Vec::new();
    c.read_to_end(&mut all).unwrap_or_else(|e| panic!("no whole answer from the door to {path} within {DOOR_TIME:?}: {e}"));
    String::from_utf8_lossy(&all).into_owned()
}

/// Your rules on Quarto's preview, here balanced: an agent's preview of a document with
/// nothing high risk starts without asking; while it runs, Quarto renders again only when
/// Corral asks (a stand-in server that writes down each request), after a save whose new
/// code nothing asks about, or that you approved in the popup; code you refused isn't
/// asked about again while it stays; and an agent's preview of a risky document waits for
/// you, and doesn't start when you refuse it. The audit log keeps each answer.
#[test]
#[ignore]
fn quarto_preview_runs_what_your_rules_allow() {
    let dir = PathBuf::from(format!("/tmp/corral-live-gate-{}", std::process::id()));
    let opener = dir.join("bin/opener");
    let run = dir.join("run");
    let live = Live::start_full("gate", &[("CORRAL_BROWSER", opener.to_str().unwrap()), ("XDG_RUNTIME_DIR", run.to_str().unwrap())], |proj| {
        let bin = proj.parent().unwrap().join("bin");
        let script = |name: &str, body: &str| {
            std::fs::write(bin.join(name), body).unwrap();
            std::fs::set_permissions(bin.join(name), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        };
        // Quarto's preview server, as far as Corral uses it: the address on stderr, and
        // each request, written down, on Corral's socket.
        std::fs::write(bin.join("quarto.py"), QUARTO_ON_A_SOCKET).unwrap();
        script("quarto", "#!/bin/sh\nexec python3 -I \"$(dirname \"$0\")/quarto.py\" \"$@\"\n");
        script("opener", "#!/bin/sh\nprintf '%s\\n' \"$1\" >> \"$(dirname \"$0\")/../opened\"\n");
        std::fs::write(proj.join("report.qmd"), "# Report\n\n```{r}\nd <- data.frame(x = 1:3)\nsummary(d)\n```\n").unwrap();
        std::fs::write(proj.join("risky.qmd"), "```{r}\ndownload.file('https://example.com/a.csv', 'a.csv')\n```\n").unwrap();
        let run = proj.parent().unwrap().join("run");
        std::fs::create_dir_all(&run).unwrap();
        std::fs::set_permissions(&run, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    });
    live.link_plugin();
    live.config(r#"{"agents":"balanced","update_check":"off"}"#);
    let report = live.dir.join("proj/report.qmd");
    let renders = || std::fs::read_to_string(live.dir.join("renders")).unwrap_or_default().lines().count();
    let opened = || std::fs::read_to_string(live.dir.join("opened")).unwrap_or_default();
    let pane = || {
        let entry = std::fs::read_to_string(live.dir.join("state/corral/previews.json")).unwrap_or_default();
        entry.split("\"pane\":\"").nth(1).and_then(|r| r.split('"').next()).map(String::from).unwrap()
    };
    // No popup should open in between: none is answered, and the request would wait.
    let no_popup = |what: &str| {
        let requests = live.dir.join("state/corral/requests");
        let open: Vec<_> = std::fs::read_dir(&requests).into_iter().flatten().flatten().map(|e| e.path())
            .filter(|p| p.to_string_lossy().ends_with(".approve.json"))
            .filter(|p| std::fs::read_to_string(p).ok().and_then(|r| field(&r, "decision")).is_some_and(|d| !Path::new(&d).exists()))
            .collect();
        assert!(open.is_empty(), "{what} asked: {open:?}");
    };

    // Nothing high risk: the agent's preview starts without asking.
    let out = live.corral(&["preview", "report.qmd"]);
    assert!(out.status.success(), "corral preview: {}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    wait_for(Duration::from_secs(30), "the browser on the preview", || opened().contains("127.0.0.1-"));
    no_popup("starting it");
    assert_eq!(renders(), 0);

    // Text, and code that only analyses: Quarto renders again, asked by Corral.
    std::fs::write(&report, "# Sales\n\n```{r}\nd <- data.frame(x = 1:3)\nsummary(d)\nplot(d)\n```\n").unwrap();
    wait_for(Duration::from_secs(20), "a render after the save", || renders() == 1);
    assert_eq!(std::fs::read_to_string(live.dir.join("renders")).unwrap().trim(), "/quarto-render/");
    no_popup("a save with nothing risky");

    // A download: it waits for you, and refused, it isn't rendered.
    let risky = "# Sales\n\n```{r}\nd <- data.frame(x = 1:3)\n```\n\n```{r}\ndownload.file('https://example.com/b.csv', 'b.csv')\n```\n";
    std::fs::write(&report, risky).unwrap();
    let request = live.answer_popup(&[], "refuse");
    assert!(request.contains("\"preview\":\"report.qmd\"") && request.contains("\"changed\":true"), "{request}");
    assert!(request.contains("download.file") && !request.contains("data.frame"), "only the new code shows: {request}");
    live.wait_screen(&pane(), &["not rendered, you refused it"]);
    // Saved again as it is: not asked again, still not rendered.
    std::fs::write(&report, format!("{risky}\nMore text.\n")).unwrap();
    live.wait_screen(&pane(), &["still has the code you refused"]);
    no_popup("the code you refused, saved again");
    assert_eq!(renders(), 1);

    // Changed, it asks again; approved, Quarto renders it.
    std::fs::write(&report, risky.replace("b.csv", "c.csv")).unwrap();
    live.answer_popup(&[], "run");
    wait_for(Duration::from_secs(20), "the render you approved", || renders() == 2);

    // An agent's preview of a document with a download waits for you; refused, it doesn't start.
    let out = live.corral(&["preview", "--stop"]);
    assert!(String::from_utf8_lossy(&out.stdout).contains("Quarto's preview stopped"), "{}", String::from_utf8_lossy(&out.stdout));
    let asked = std::thread::scope(|s| {
        let waiting = s.spawn(|| live.corral(&["preview", "risky.qmd"]));
        let request = live.answer_popup(&[], "refuse");
        assert!(request.contains("\"preview\":\"risky.qmd\"") && request.contains("\"changed\":false"), "{request}");
        waiting.join().unwrap()
    });
    assert_eq!(asked.status.code(), Some(3), "{}", String::from_utf8_lossy(&asked.stdout));
    assert!(String::from_utf8_lossy(&asked.stdout).contains("the preview didn't start"), "{}", String::from_utf8_lossy(&asked.stdout));
    let tabs = live.run("herdr", &["tab", "list", "--workspace", &live.workspace]);
    assert!(!tabs.contains("\"label\":\"quarto\""), "{tabs}");

    // The audit log keeps each answer, as for corral eval.
    let audit = std::fs::read_to_string(live.dir.join("state/corral/audit.jsonl")).unwrap();
    let previews: Vec<&str> = audit.lines().filter(|l| l.contains("\"lang\":\"preview\"")).collect();
    for decision in ["allowed", "refused"] {
        assert!(previews.iter().any(|l| l.contains(&format!("\"decision\":\"{decision}\""))), "no {decision} in {previews:?}");
    }
    assert!(previews.iter().any(|l| l.contains("risky.qmd") && l.contains("\"decision\":\"refused\"")), "{previews:?}");
}

/// `corral render`, from an agent, under the balanced profile: a document with nothing high
/// risk is rendered at once, with Quarto's messages, in the format asked for too; one that
/// downloads waits for the user, and refused, isn't rendered (exit 3). With results kept
/// from the agent, it hears only where the document went; a format's name is checked; each
/// render goes in the audit log.
#[test]
#[ignore]
fn quarto_render_runs_what_your_rules_allow() {
    let live = Live::start_full("render", &[], |proj| {
        let bin = proj.parent().unwrap().join("bin");
        // Quarto's render, as far as Corral uses it: the document next to its source, in
        // the format asked for, and Quarto's messages on stderr (one with a result).
        std::fs::write(bin.join("quarto.py"), concat!(
            "import json, os, sys\n",
            "args = sys.argv[1:]\n",
            // Its inspect, as Quarto 1.10 answers it: the format (revealjs writes HTML too),
            // the file's name (output-file) and a website's output folder.
            "if args[0] == 'inspect':\n",
            "    doc = os.path.abspath(args[1])\n",
            "    text = open(doc).read()\n",
            "    if 'inspect fails' in text:\n",
            "        sys.exit(1)\n",
            "    root = os.path.dirname(doc)\n",
            "    while root != '/' and not os.path.exists(os.path.join(root, '_quarto.yml')):\n",
            "        root = os.path.dirname(root)\n",
            "    config = {'project': {'output-dir': '_site'}} if root != '/' else {}\n",
            "    name = os.path.splitext(os.path.basename(doc))[0] + '.html'\n",
            "    for line in text.splitlines():\n",
            "        if line.startswith('output-file:'):\n",
            "            name = line.split(':', 1)[1].strip()\n",
            "    kind = 'revealjs' if 'format: revealjs' in text else 'html'\n",
            "    print(json.dumps({'formats': {kind: {'pandoc': {'output-file': name}, 'render': {'output-ext': 'html'}}},\n",
            "                      'project': {'dir': root if config else os.path.dirname(doc), 'config': config}}))\n",
            "    sys.exit(0)\n",
            "if args[0] != 'render':\n",
            "    sys.exit(2)\n",
            "to = args[args.index('--to') + 1] if '--to' in args else 'html'\n",
            "out = os.path.splitext(args[1])[0] + '.' + to\n",
            "sys.stderr.write('processing file: report.qmd\\n  mean income: 52817\\n')\n",
            "open(out, 'w').write('rendered\\n')\n",
            "sys.stderr.write('Output created: %s\\n' % os.path.basename(out))\n")).unwrap();
        std::fs::write(bin.join("quarto"), "#!/bin/sh\nexec python3 -I \"$(dirname \"$0\")/quarto.py\" \"$@\"\n").unwrap();
        std::fs::set_permissions(bin.join("quarto"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        std::fs::write(proj.join("report.qmd"), "# Report\n\n```{r}\nd <- data.frame(x = 1:3)\nsummary(d)\n```\n").unwrap();
        std::fs::write(proj.join("risky.qmd"), "```{r}\ndownload.file('https://example.com/a.csv', 'a.csv')\n```\n").unwrap();
        std::fs::write(proj.join("page.html"), "<p>A page</p>\n").unwrap();
        // A website: Quarto renders its pages into _site; an older HTML next to one stays behind.
        for d in ["site/posts", "site/_site/posts", "doc"] {
            std::fs::create_dir_all(proj.join(d)).unwrap();
        }
        std::fs::write(proj.join("site/_quarto.yml"), "project:\n  type: website\n").unwrap();
        std::fs::write(proj.join("site/posts/a.qmd"), "# A\n").unwrap();
        std::fs::write(proj.join("site/posts/slides.qmd"), "---\nformat: revealjs\n---\n## A\n").unwrap();
        std::fs::write(proj.join("site/posts/broken.qmd"), "inspect fails\n").unwrap();
        for f in ["site/posts/a.html", "site/posts/broken.html", "site/_site/posts/a.html", "site/_site/posts/slides.html"] {
            std::fs::write(proj.join(f), "html\n").unwrap();
        }
        // A document of its own that names its HTML.
        std::fs::write(proj.join("doc/pub.qmd"), "---\noutput-file: published.html\n---\n").unwrap();
        std::fs::write(proj.join("doc/pub.html"), "old\n").unwrap();
        std::fs::write(proj.join("doc/published.html"), "rendered\n").unwrap();
        // Notes that only mention output-file in their text (inspect fails on them): no question to Quarto.
        std::fs::write(proj.join("doc/notes.md"), "# Notes\n\nUse output-file: to rename it; inspect fails on this text.\n").unwrap();
        std::fs::write(proj.join("doc/notes.html"), "rendered\n").unwrap();
    });
    live.link_plugin();
    live.config(r#"{"agents":"balanced","agent_output":"full","update_check":"off"}"#);
    let proj = live.dir.join("proj");
    let said = |out: &Output| String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);

    // Nothing high risk: rendered at once, and the agent sees what Quarto said.
    let out = live.corral(&["render", "report.qmd"]);
    assert!(out.status.success(), "{}", said(&out));
    assert!(proj.join("report.html").exists());
    assert!(said(&out).contains("Output created: report.html") && said(&out).contains("mean income"), "{}", said(&out));
    let out = live.corral(&["render", "report.qmd", "--to", "pdf"]);
    assert!(out.status.success() && proj.join("report.pdf").exists(), "{}", said(&out));
    // Only a format's name: nothing Quarto would read as an option or a path.
    let out = live.corral(&["render", "report.qmd", "--to=../x"]);
    assert!(!out.status.success() && said(&out).contains("isn't a format's name"), "{}", said(&out));

    // A download waits for the user; refused, nothing is rendered.
    let corral = corral_under_test();
    let risky = std::thread::spawn({
        let mut cmd = live.command(corral.to_str().unwrap());
        cmd.args(["render", "risky.qmd"]).stdin(Stdio::null());
        move || cmd.output().unwrap()
    });
    let request = live.answer_popup(&[], "refuse");
    assert!(request.contains("\"render\":true") && request.contains("download.file"), "{request}");
    let out = risky.join().unwrap();
    assert_eq!(out.status.code(), Some(3), "{}", said(&out));
    assert!(said(&out).contains("it wasn't rendered"), "{}", said(&out));
    assert!(!proj.join("risky.html").exists(), "rendered though refused");

    // A report rendered again and again asks once: what you allow for it holds for the
    // session, after it is edited too, until it does something new.
    let render = |doc: &'static str, answer: Option<&str>| {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut cmd = live.command(corral.to_str().unwrap());
        cmd.args(["render", doc]).stdin(Stdio::null());
        std::thread::spawn(move || tx.send(cmd.output().unwrap()));
        let request = answer.map(|a| live.answer_popup(&[], a)).unwrap_or_default();
        let out = rx.recv_timeout(Duration::from_secs(30)).unwrap_or_else(|_| {
            live.answer_popup(&[], "refuse");
            panic!("{doc} asked again")
        });
        (out.status.code(), request)
    };
    let text = "```{r}\nload <- function(f) sys.source(f, envir = globalenv())\nload(f)\nn <- nchar(Sys.getenv('DB_PASSWORD'))\n```\n";
    std::fs::write(proj.join("team.qmd"), text).unwrap();
    let (code, request) = render("team.qmd", Some("run-session"));
    assert_eq!(code, Some(0));
    assert!(request.contains(r#""allow":"$DB_PASSWORD, sys.source (team.qmd)""#) && request.contains(r#""yes_keeps":true"#), "{request}");
    assert_eq!(render("team.qmd", None).0, Some(0));
    std::fs::write(proj.join("team.qmd"), format!("# Title\n\n{text}\n```{{r}}\nsummary(n)\n```\n")).unwrap();
    assert_eq!(render("team.qmd", None).0, Some(0));
    // The console, too: the same credential.
    let (code, said_there) = live.eval(&["cat('there', nchar(Sys.getenv('DB_PASSWORD')), '\\n')"]);
    assert!(code == 0 && said_there.contains("there"), "{said_there}");
    std::fs::write(proj.join("team.qmd"), format!("{text}\n```{{r}}\nsystem2('true')\n```\n")).unwrap();
    let (code, request) = render("team.qmd", Some("refuse"));
    assert_eq!(code, Some(3));
    assert!(request.contains(r#""why":["runs system commands: system2 (team.qmd)"]"#), "only what is new: {request}");
    let log = std::fs::read_to_string(live.dir.join("state/corral/audit.jsonl")).unwrap();
    let team: Vec<&str> = log.lines().filter(|l| l.contains("team.qmd") && l.contains(r#""lang":"render""#)).collect();
    assert!(team[0].contains(r#""granted":["secrets: $DB_PASSWORD","dynamic: sys.source (team.qmd)"]"#) && team[0].contains(r#""asked":true"#), "{team:?}");
    assert!(team[1].contains(r#""allowed":["secrets: $DB_PASSWORD","dynamic: sys.source (team.qmd)"]"#) && !team[1].contains(r#""asked""#), "{team:?}");

    // Results kept from the agent: where the document went, not Quarto's messages.
    live.config(r#"{"agents":"balanced","agent_output":"structure","update_check":"off"}"#);
    std::fs::remove_file(proj.join("report.html")).unwrap();
    let out = live.corral(&["render", "report.qmd"]);
    assert!(out.status.success() && proj.join("report.html").exists(), "{}", said(&out));
    // Where it went, from Quarto's folder: a path that works from anywhere.
    let html = std::fs::canonicalize(&proj).unwrap().join("report.html");
    assert!(said(&out).contains(&format!("Quarto rendered report.qmd: {}.", html.display())) && said(&out).contains("agent_output structure"), "{}", said(&out));
    assert!(!said(&out).contains("mean income"), "a result reached the agent: {}", said(&out));

    // Each render the agent asked for, in the audit log.
    let audit = live.run("corral", &["audit", "--json", "--last", "10"]);
    assert!(audit.contains("\"lang\":\"render\"") || audit.contains("\"lang\": \"render\""), "{audit}");

    // The document in the editor, with a change not saved yet.
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    std::fs::create_dir_all(live.dir.join("config/fresh/plugins")).unwrap();
    std::fs::copy(repo.join("fresh/config.json"), live.dir.join("config/fresh/config.json")).unwrap();
    std::fs::copy(repo.join("fresh/plugins/corral.ts"), live.dir.join("config/fresh/plugins/corral.ts")).unwrap();
    let out = live.corral(&["script", "--editor", &fresh_under_test()]);
    assert!(out.status.success(), "corral script: {}", said(&out));
    let panes = live.run("herdr", &["pane", "list"]);
    let script = panes.split("\"label\":\"corral:script\"").nth(1).and_then(|p| p.split("\"pane_id\":\"").nth(1))
        .and_then(|p| p.split('"').next()).unwrap_or_else(|| panic!("no script pane in {panes}")).to_string();
    live.wait_screen(&script, &["draft"]);
    live.run("herdr", &["pane", "send-keys", &script, "ctrl+o"]);
    std::thread::sleep(Duration::from_millis(500));
    live.run("herdr", &["pane", "send-text", &script, &proj.join("report.qmd").display().to_string()]);
    live.run("herdr", &["pane", "send-keys", &script, "enter"]);
    live.wait_screen(&script, &["# Report"]);
    live.run("herdr", &["pane", "send-text", &script, "Edited. "]);
    live.wait_screen(&script, &["Edited. # Report"]);
    let saved = || std::fs::read_to_string(proj.join("report.qmd")).unwrap();

    // An agent's render reads the file as it is on disk, and leaves the editor alone.
    std::fs::remove_file(proj.join("report.html")).unwrap();
    let out = live.corral(&["render"]);
    assert!(out.status.success() && proj.join("report.html").exists(), "{}", said(&out));
    assert!(saved().starts_with("# Report"), "the agent's render saved the user's change");

    // A person's render (the palette's) saves the document first: Quarto renders the change.
    let out = live.command("corral").env("HERDR_PLUGIN_ID", "corral").arg("render").output().unwrap();
    assert!(out.status.success(), "{}", said(&out));
    assert!(saved().starts_with("Edited. # Report"), "not saved before the render: {}", saved());

    // Its HTML in the browser (here printed): from the editor's document, as the palette's
    // "HTML: open…" does, or named.
    let opened = |args: &[&str]| {
        let out = live.command("corral").env("CORRAL_BROWSER", "print").arg("open").args(args).output().unwrap();
        assert!(out.status.success(), "{}", said(&out));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    let url = format!("file://{}", proj.join("report.html").display());
    assert_eq!(opened(&["--html"]), url);
    assert_eq!(opened(&["report.qmd"]), url);
    assert_eq!(opened(&["report.html"]), url);
    let out = live.command("corral").env("CORRAL_BROWSER", "print").args(["open", "risky.qmd"]).output().unwrap();
    assert!(!out.status.success() && said(&out).contains("render it first"), "{}", said(&out));
    // A page of a website: the one Quarto rendered in the project's output folder.
    let site = std::fs::canonicalize(proj.join("site")).unwrap();
    assert_eq!(opened(&["site/posts/a.qmd"]), format!("file://{}", site.join("_site/posts/a.html").display()));
    assert_eq!(opened(&["site/posts/slides.qmd"]), format!("file://{}", site.join("_site/posts/slides.html").display()));
    assert_eq!(opened(&["doc/pub.qmd"]), format!("file://{}", proj.join("doc/published.html").display()));
    assert_eq!(opened(&["doc/notes.md"]), format!("file://{}", proj.join("doc/notes.html").display()));
    // When Quarto can't say, an error: never the older HTML next to the document.
    let out = live.command("corral").env("CORRAL_BROWSER", "print").args(["open", "site/posts/broken.qmd"]).output().unwrap();
    assert!(!out.status.success() && said(&out).contains("quarto inspect broken.qmd"), "{}", said(&out));
    assert_eq!(opened(&["HTTP://localhost:8080/?q=A"]), "HTTP://localhost:8080/?q=A");

    // Or the file selected in the editor's file explorer, which the arrows preview: up
    // from the document in the editor, where the explorer starts.
    live.run("herdr", &["pane", "send-keys", &script, "ctrl+e"]);
    let page = format!("file://{}", proj.join("page.html").display());
    let selected = (0..6).any(|_| {
        live.run("herdr", &["pane", "send-keys", &script, "up"]);
        std::thread::sleep(Duration::from_millis(400));
        // On the way, a document not rendered yet (risky.qmd) is an error: only the page counts.
        let out = live.command("corral").env("CORRAL_BROWSER", "print").args(["open", "--html"]).output().unwrap();
        String::from_utf8_lossy(&out.stdout).trim() == page
    });
    assert!(selected, "page.html, selected in the explorer, didn't open:\n{}", live.screen(&script));
}

/// A Quarto document in the editor, with Corral's keys: Ctrl+R runs the statement under
/// the cursor in the console of its chunk's language and moves on, from the text to the
/// next chunk; F6 runs the chunk, F7 the chunks above, F5 all of them. A {sql} chunk runs
/// in R, as knitr runs it, on the session's data frames or on the connection it names.
#[test]
#[ignore]
fn a_quarto_document_runs_chunk_by_chunk() {
    let live = Live::start_full("quarto", &[], |proj| {
        std::fs::write(proj.join("report.qmd"), concat!(
            "---\ntitle: \"Chunks\"\n---\n\nText before the chunks.\n\n",
            "```{r}\nd <- data.frame(g = c(\"a\", \"b\", \"b\"))\nn <- nrow(d) |>\n  sum()\n",
            "db <- DBI::dbConnect(duckdb::duckdb())\ninvisible(DBI::dbExecute(db, \"CREATE TABLE t AS SELECT 1 AS v\"))\n",
            "t <- data.frame(v = 2)\n```\n\n",
            "```{python}\ndef twice(v):\n    return v * 2\n\ny = twice(21)\n```\n\n",
            "```{sql}\n--| output.var: counts\nSELECT g, count(*) AS k FROM d GROUP BY g ORDER BY g\n```\n\n",
            "```{sql connection=db, output.var=\"from_db\"}\nSELECT v FROM t\n```\n\n",
            "```{r}\nz <- nrow(counts) + from_db$v\n```\n\n",
            "```{r}\n#| eval: false\nskipped <- TRUE\n```\n",
        )).unwrap();
    });
    // Corral's editor configuration and plugin, as an install leaves them.
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    std::fs::create_dir_all(live.dir.join("config/fresh/plugins")).unwrap();
    std::fs::copy(repo.join("fresh/config.json"), live.dir.join("config/fresh/config.json")).unwrap();
    std::fs::copy(repo.join("fresh/plugins/corral.ts"), live.dir.join("config/fresh/plugins/corral.ts")).unwrap();
    // The cursor's line, read below in the status bar, needs the room the buttons take
    // in a pane this narrow.
    live.config(r#"{"agents":"on","update_check":"off","editor_buttons":"off"}"#);
    // Fresh's sockets go in a folder of the test's own.
    let run = live.dir.join("run");
    std::fs::create_dir_all(&run).unwrap();
    std::fs::set_permissions(&run, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    let split = live.run("herdr", &["pane", "split", &live.console, "--direction", "down"]);
    let pane = field(&split, "pane_id").unwrap_or_else(|| panic!("no pane in {split}"));
    live.run("herdr", &["pane", "run", &pane,
        &format!("XDG_RUNTIME_DIR={} {} --no-restore --locale en report.qmd", run.display(), fresh_under_test())]);
    live.wait_screen(&pane, &["Text before the chunks."]);

    let r = |code: &str| live.eval(&[code]).1;
    // The document's own DuckDB connection: R's duckdb 2 asks in an interactive R whether
    // to create ~/.duckdb when it isn't there (a new machine, CI), and the console would
    // wait for the answer. A folder of the session's, as a person can set.
    r("options(duckdb.home = file.path(tempdir(), 'duckdb'))");
    let key = |k: &str| live.run("herdr", &["pane", "send-keys", &pane, k]);
    let until = |what: &str, code: &str| {
        let end = Instant::now() + Duration::from_secs(30);
        while !r(code).contains("TRUE") {
            assert!(Instant::now() < end, "{what} wasn't ready after 30s\nconsole:\n{}\neditor:\n{}", live.screen(&live.console), live.screen(&pane));
            std::thread::sleep(Duration::from_millis(200));
        }
    };

    // From the text, Ctrl+R only moves to the next chunk (to its first line, Ln 8: the
    // status bar is too narrow here for the message); then it runs statement by statement.
    key("ctrl+r");
    live.wait_screen(&pane, &["Ln 8, Col 1"]);
    // Each key once the one before it has moved the cursor, as a person presses them.
    key("ctrl+r");
    live.wait_screen(&pane, &["Ln 9, Col 1"]);
    key("ctrl+r");
    live.wait_screen(&pane, &["Ln 11, Col 1"]);
    until("n, from a statement over two lines", "cat(exists('n') && n == 3)");
    assert!(r("cat(exists('db'))").contains("FALSE"), "Ctrl+R ran more than the statement");
    // F6: the whole chunk, then the cursor is on the next one, in Python.
    key("f6");
    until("the rest of the R chunk", "cat(exists('db'))");
    live.wait_screen(&pane, &["Ln 17, Col 1"]);
    key("f6");
    wait_for(Duration::from_secs(60), "y in Python", || live.eval(&["--lang", "python", "print(y)"]).1.contains("42"));
    live.wait_screen(&pane, &["Ln 24, Col 1"]);
    // A {sql} chunk runs in R, where the data frame d is, and output.var names its result.
    key("ctrl+r");
    until("counts, from SQL on the session's data frames", "cat(exists('counts') && nrow(counts) == 2)");
    live.wait_screen(&pane, &["Ln 29, Col 1"]);
    // On the connection the chunk names: its table t, not the data frame t of the session.
    key("f6");
    until("from_db, from the connection", "cat(exists('from_db') && from_db$v == 1)");
    live.wait_screen(&pane, &["Ln 33, Col 1"]);
    key("ctrl+r");
    until("z, from the last chunk that runs", "cat(exists('z') && z == 3)");
    // On to the next chunk, past its option line.
    live.wait_screen(&pane, &["Ln 38, Col 1"]);
    for _ in 0..5 {
        key("up");
    }
    live.wait_screen(&pane, &["Ln 33, Col 1"]);
    // F7 runs the chunks above the cursor, not the one it is in; F5 runs them all, but
    // for the one with eval: false, which knitr leaves out too.
    r("rm(z, counts)");
    key("f7");
    until("counts again, from the chunks above", "cat(exists('counts'))");
    assert!(r("cat(exists('z'))").contains("FALSE"), "F7 ran the chunk the cursor is in");
    key("f5");
    until("z again, from every chunk", "cat(exists('z') && z == 3)");
    assert!(r("cat(exists('skipped'))").contains("FALSE"), "F5 ran the chunk with eval: false");
}

/// A .sql file that names a connection at its top (`-- connection: db`) runs on it, with
/// Ctrl+R and with F5: its tables, never a data frame of the same name. Without the line,
/// SQL runs on the session's data frames; with the line below a statement, nothing runs.
#[test]
#[ignore]
fn a_sql_file_runs_on_the_connection_it_names() {
    let live = Live::start_full("sqlfile", &[], |proj| {
        std::fs::write(proj.join("db.sql"), concat!(
            "/* The visits,\n   from the database */\n-- connection: db\n",
            "-- name: first\nSELECT v FROM t;\n\n",
            "-- name: second\nSELECT v * 10 AS v FROM t;\n",
        )).unwrap();
        std::fs::write(proj.join("frames.sql"), "-- name: framed\nSELECT v FROM t;\n/* Before:\n-- connection: db\n*/\n").unwrap();
        std::fs::write(proj.join("late.sql"), "-- name: late\nSELECT v FROM t;\n-- connection: db\nSELECT 1 AS v;\n").unwrap();
    });
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    std::fs::create_dir_all(live.dir.join("config/fresh/plugins")).unwrap();
    // Only the cursor's line and the messages in the status bar: this pane is too narrow for more.
    let mut config = std::fs::read_to_string(repo.join("fresh/config.json")).unwrap();
    let bar = config.find("\"status_bar\": {").unwrap();
    let end = bar + config[bar..].find("\n    }").unwrap() + "\n    }".len();
    config.replace_range(bar..end, r#""status_bar": {"left": ["{cursor}", "{messages}"], "right": []}"#);
    std::fs::write(live.dir.join("config/fresh/config.json"), config).unwrap();
    std::fs::copy(repo.join("fresh/plugins/corral.ts"), live.dir.join("config/fresh/plugins/corral.ts")).unwrap();
    let run = live.dir.join("run");
    std::fs::create_dir_all(&run).unwrap();
    std::fs::set_permissions(&run, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();

    let r = |code: &str| live.eval(&[code]).1;
    // A folder of the session's for DuckDB, as in a_quarto_document_runs_chunk_by_chunk.
    r("options(duckdb.home = file.path(tempdir(), 'duckdb'))");
    r("db <- DBI::dbConnect(duckdb::duckdb()); invisible(DBI::dbExecute(db, 'CREATE TABLE t AS SELECT 1 AS v')); t <- data.frame(v = 2)");
    let split = live.run("herdr", &["pane", "split", &live.console, "--direction", "down"]);
    let pane = field(&split, "pane_id").unwrap_or_else(|| panic!("no pane in {split}"));
    let key = |k: &str| live.run("herdr", &["pane", "send-keys", &pane, k]);
    let edit = |file: &str, shows: &str| {
        live.run("herdr", &["pane", "run", &pane,
            &format!("XDG_RUNTIME_DIR={} {} --no-restore --locale en {file}", run.display(), fresh_under_test())]);
        live.wait_screen(&pane, &[shows, "Ln 1, Col 1"]);
    };
    let close = || {
        key("ctrl+q");
        std::thread::sleep(Duration::from_secs(1));
    };
    let until = |what: &str, code: &str| {
        let end = Instant::now() + Duration::from_secs(30);
        while !r(code).contains("TRUE") {
            assert!(Instant::now() < end, "{what} wasn't ready after 30s\nconsole:\n{}\neditor:\n{}", live.screen(&live.console), live.screen(&pane));
            std::thread::sleep(Duration::from_millis(200));
        }
    };

    // Ctrl+R: the first statement, with the line above it, and the next one, without it.
    edit("db.sql", "from the database");
    key("ctrl+r");
    until("first, from the connection", "cat(exists('first') && first$v == 1)");
    live.wait_screen(&pane, &["Ln 7, Col 1"]);
    assert!(r("cat(exists('second'))").contains("FALSE"), "Ctrl+R ran more than the statement");
    key("ctrl+r");
    until("second, from the connection", "cat(exists('second') && second$v == 10)");
    // F5: the whole file, on the same connection.
    r("rm(first, second)");
    key("f5");
    until("both, from the whole file", "cat(exists('first') && exists('second') && first$v == 1 && second$v == 10)");
    close();

    // Without the line, or with it only in a block comment: the session's data frame.
    edit("frames.sql", "framed");
    key("ctrl+r");
    until("framed, from the data frame", "cat(exists('framed') && framed$v == 2)");
    close();

    // The line below a statement: the status bar says where it goes, and nothing runs.
    edit("late.sql", "late");
    for k in ["ctrl+r", "f5"] {
        key(k);
        live.wait_screen(&pane, &["Corral: one -- connection: line"]);
        std::thread::sleep(Duration::from_secs(1));
        assert!(r("cat(exists('late'))").contains("FALSE"), "{k} ran a file with its connection in the wrong place");
    }
}

/// Mirador's Database tab on a real PostgreSQL: the project's .env, a table, SQL, nothing
/// written, a query cancelled on the server when the page hangs up, and the rows in the R and
/// Python sessions. It needs a server it may write to: CORRAL_TEST_PG="host port user password
/// database"; without it, there is nothing to check.
#[test]
#[ignore]
fn a_database_is_read_only_and_its_rows_reach_the_console() {
    use std::io::{Read, Write};
    let Ok(server) = std::env::var("CORRAL_TEST_PG") else {
        eprintln!("skipped: CORRAL_TEST_PG isn't set");
        return;
    };
    let v: Vec<&str> = server.split_whitespace().collect();
    let [host, port, user, password, database] = v[..] else { panic!("CORRAL_TEST_PG is \"host port user password database\"") };
    let live = Live::start_full("database", &[], |proj| {
        std::fs::write(proj.join(".env"), format!("DB_HOST={host}\nDB_PORT={port}\nDB_NAME={database}\nDB_USER={user}\nDB_PASSWORD=\"{password}\"\n")).unwrap();
    });
    // A home of its own for Mirador: DuckDB keeps its extensions there, and yours stay as they are.
    let home = live.dir.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let data = std::env::var("XDG_DATA_HOME").unwrap_or_else(|_| format!("{}/.local/share", std::env::var("HOME").unwrap()));
    let started = live.command("corral").env("HOME", &home).env("XDG_DATA_HOME", &data).args(["mirador", "--url"]).output().unwrap();
    assert!(started.status.success());
    let (at, token) = live.mirador();
    let sid = live.session_id("r");
    let get = |path: &str| {
        let sep = if path.contains('?') { "&" } else { "?" };
        String::from_utf8_lossy(&mirador_get(at, &format!("/api/db/{path}{sep}token={token}")).1).to_string()
    };
    let post = |path: &str, body: &str| {
        let mut c = std::net::TcpStream::connect(("127.0.0.1", at)).unwrap();
        write!(c, "POST /api/db/{path}?token={token} HTTP/1.1\r\nHost: 127.0.0.1:{at}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        let mut all = String::new();
        c.read_to_string(&mut all).unwrap();
        all.split_once("\r\n\r\n").map(|(_, b)| b.to_string()).unwrap_or_default()
    };

    let found = get(&format!("connections?session={sid}"));
    assert!(!found.contains(password), "the page got the password: {found}");
    let con = field(&found, "id").unwrap_or_else(|| panic!("no connection in {found}"));
    // DuckDB's extension comes only when asked for.
    assert!(get(&format!("tables?connection={con}")).contains(r#""need":"extension""#));
    assert_eq!(post("extension", "{}"), r#"{"ok":true}"#);

    let own = PathBuf::from(&data).join("corral/tools/bin/duckdb");
    let seed = |sql: &str| {
        let out = Command::new(if own.exists() { own.as_path() } else { Path::new("duckdb") }).env("HOME", &home).env("DUCKDB_AGENT_MODE", "0")
            .envs([("PGHOST", host), ("PGPORT", port), ("PGUSER", user), ("PGPASSWORD", password), ("PGDATABASE", database)])
            .args(["-init", "/dev/null", "-csv", "-noheader", "-c", &format!("LOAD postgres; ATTACH '' AS db (TYPE postgres); {sql}")]).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    seed("CREATE OR REPLACE TABLE db.public.corral_visits AS SELECT g AS id, 'region ' || g % 4 AS region, g * 1.5::DOUBLE AS cost FROM range(1, 1001) t(g); \
          CALL postgres_execute('db', 'ALTER TABLE corral_visits ADD PRIMARY KEY (id)');");
    assert!(get(&format!("tables?connection={con}")).contains("corral_visits"));

    let open = |what: &str, body: String| {
        let reply = post(what, &format!(r#"{{"connection":"{con}",{body}}}"#));
        field(&reply, "id").unwrap_or_else(|| panic!("no view: {reply}"))
    };
    let table = open("table", r#""schema":"public","name":"corral_visits""#.into());
    // region == "region 1", the dearest first
    let page = get(&format!("rows?id={table}&limit=2&sort=cost&desc=1&filters=%5B%7B%22text%22%3A%22region%20%3D%3D%20%5C%22region%201%5C%22%22%7D%5D"));
    assert!(page.contains(r#""id":"997""#) && page.contains(r#""id":"993""#) && page.contains(r#""more":true"#), "{page}");

    // The filters people write in R, and DuckDB's own functions, as in a dataset.
    let odd = get(&format!("rows?id={table}&filters=%5B%7B%22text%22%3A%22!is.nan(COST)%20%26%20id%20%2F%202%20%3D%3D%201.5%22%7D%5D"));
    assert!(odd.contains(r#""id":"3""#) && !odd.contains(r#""id":"2""#), "{odd}");
    let suggested = get(&format!("columns?connection={con}"));
    assert!(suggested.contains("corral_visits") && suggested.contains(r#""region""#), "{suggested}");

    // Nothing you write changes anything.
    let sql = |q: &str| get(&format!("rows?id={}", open("sql", format!(r#""sql":"{q}""#))));
    let counted = sql("select region, count(*) n from corral_visits group by 1");
    assert!(counted.contains(r#""total":4"#), "{counted}");
    // Turning read-only off holds for nothing after it.
    assert!(sql("select set_config('default_transaction_read_only', 'off', false) as now").contains(r#""now":"off""#));
    for q in ["delete from corral_visits", "select 1) x; delete from corral_visits; --",
              "with d as (delete from corral_visits returning *) select * from d", "select lo_create(0)"] {
        let said = sql(q);
        assert!(said.contains(r#""error""#), "{q} ran: {said}");
    }
    assert_eq!(seed("SELECT count(*) FROM db.public.corral_visits;"), "1000");

    // The page hangs up: the server stops the query.
    let slow = open("sql", r#""sql":"select count(*) as corral_slow from generate_series(1, 20000000000)""#.into());
    let mut c = std::net::TcpStream::connect(("127.0.0.1", at)).unwrap();
    write!(c, "GET /api/db/rows?id={slow}&token={token} HTTP/1.1\r\nHost: 127.0.0.1:{at}\r\n\r\n").unwrap();
    let running = || seed("SELECT * FROM postgres_query('db', 'SELECT count(*) FROM pg_stat_activity WHERE state = ''active'' \
                           AND pid <> pg_backend_pid() AND query LIKE ''%corral_slow%''');") != "0";
    wait_for(Duration::from_secs(10), "the slow query on the server", running);
    drop(c);
    wait_for(Duration::from_secs(5), "the server to stop the query", || !running());
    let after = get(&format!("rows?id={table}&limit=1"));
    assert!(after.contains(r#""id":"1""#), "the database didn't answer after a cancelled query: {after}");

    // Every row, not just the page's, in both languages.
    let send = |sid: &str| {
        let sent = post("send", &format!(r#"{{"id":"{table}","session":"{sid}","name":"visitas","filters":"[{{\"text\":\"region == 'region 1'\"}}]"}}"#));
        assert!(sent.contains(r#""rows":250"#), "{sent}");
    };
    let reaches = |lang: &[&str], code: &str| {
        let end = Instant::now() + Duration::from_secs(30);
        let ask = [lang, &[code]].concat();
        while !live.eval(&ask).1.contains("250 187125") {
            assert!(Instant::now() < end, "the rows didn't reach the console:\n{}\n{}", live.eval(&ask).1, live.screen(&live.console));
            std::thread::sleep(Duration::from_millis(200));
        }
    };
    // 1, 5, 9… 997, each times 1.5: 250 rows that add up to 187125.
    send(&sid);
    reaches(&[], "cat(nrow(visitas), sum(visitas$cost))");
    live.eval(&["--lang", "python", "1"]);
    send(&live.session_id("python"));
    reaches(&["--lang", "python"], "c = visitas['cost']; print(len(c), round(sum(c.to_pylist() if hasattr(c, 'to_pylist') else c)))");
    seed("CALL postgres_execute('db', 'DROP TABLE corral_visits');");
}

/// An agent's own shell command that runs R or Python code that is high risk waits for
/// the user, as `corral eval` does (the hook before its shell tool runs `corral
/// _shell-check`): a script that reads the database password asks, naming the script and
/// with the agent's own words, and refused, the hook stops the command with why; `a` on
/// code that reads credentials stops asking about the same for the session. Everyday shell
/// commands and a script that only analyses go at once, with no popup, and so does every
/// command from a pane outside herdr.
#[test]
#[ignore]
fn an_agents_own_shell_command_asks_when_its_code_is_risky() {
    let live = Live::start_full("gate", &[], |proj| {
        std::fs::create_dir_all(proj.join("scripts")).unwrap();
        std::fs::write(proj.join("scripts/load.R"), "pw <- nchar(Sys.getenv('DB_PASSWORD'))\ncat('loaded\\n')\n").unwrap();
        std::fs::write(proj.join("scripts/plot.R"), "x <- c(3, 1, 2)\ncat(sort(x), '\\n')\n").unwrap();
    });
    live.link_plugin();
    live.config(r#"{"agents":"balanced","update_check":"off"}"#);
    let proj = live.dir.join("proj");
    // What Claude Code's PreToolUse hook gets, and what it answers.
    let check_from = |pane: Option<&str>, id: &str, command: &str| -> String {
        let input = format!(r#"{{"session_id":"s","cwd":{:?},"hook_event_name":"PreToolUse","tool_name":"Bash","tool_use_id":"{id}","tool_input":{{"command":{:?},"description":"Loads the visits to count them"}}}}"#,
                            proj.display().to_string(), command);
        let mut c = live.command("corral");
        if let Some(p) = pane {
            c.env("HERDR_PANE_ID", p);
        }
        let mut child = c.args(["_shell-check", "claude"]).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        std::io::Write::write_all(&mut child.stdin.take().unwrap(), input.as_bytes()).unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let check = |id: &str, command: &str| check_from(Some(&live.console), id, command);
    // Lets it run without a popup, or the test fails instead of waiting for one.
    let unasked = |id: &str, command: &str| {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::scope(|s| {
            s.spawn(|| tx.send(check(id, command)).unwrap());
            rx.recv_timeout(Duration::from_secs(20)).unwrap_or_else(|_| {
                live.answer_popup(&[], "refuse");
                panic!("this asked, and shouldn't have: {command}")
            })
        })
    };
    assert_eq!(unasked("t1", "git status; head -3 data/visits.csv"), "");
    assert_eq!(unasked("t2", "cd scripts/.. && Rscript scripts/plot.R > logs/plot.txt 2>&1"), "");
    // A script that reads the password: the user is asked, and says no.
    let (out, request) = std::thread::scope(|s| {
        let asking = s.spawn(|| check("t3", "Rscript scripts/load.R"));
        let request = live.answer_popup(&[], "refuse");
        (asking.join().unwrap(), request)
    });
    assert!(request.contains("$DB_PASSWORD (scripts/load.R)") && request.contains("\"shell\":\"Rscript scripts/load.R\""), "{request}");
    assert!(request.contains("Loads the visits to count them") && request.contains("DB_PASSWORD"), "the agent's words and the script's code: {request}");
    assert!(out.contains(r#""permissionDecision":"deny""#) && out.contains("refused"), "{out}");
    // `a` on code that reads credentials: the same doesn't ask again in the session.
    let inline = r#"Rscript -e 'cat(nchar(Sys.getenv("DB_PASSWORD")))'"#;
    let (out, request) = std::thread::scope(|s| {
        let asking = s.spawn(|| check("t4", inline));
        let request = live.answer_popup(&[], "run-session");
        (asking.join().unwrap(), request)
    });
    assert_eq!(out, "", "a yes lets it run");
    assert!(request.contains(r#""allow":"$DB_PASSWORD""#), "{request}");
    assert_eq!(unasked("t5", inline), "");
    // The same credential from a script, and in the console: one thing, allowed once.
    assert_eq!(unasked("t7", "Rscript scripts/load.R"), "");
    // Outside herdr, nothing to say: the agent's own rules decide.
    assert_eq!(check_from(None, "t6", "Rscript scripts/load.R"), "");
    let audit = std::fs::read_to_string(live.dir.join("state/corral/audit.jsonl")).unwrap();
    let gate: Vec<&str> = audit.lines().filter(|l| l.contains(r#""lang":"gate""#)).collect();
    assert!(gate.iter().any(|l| l.contains(r#""decision":"refused""#) && l.contains(r#""call":"t3""#)), "{audit}");
    assert!(gate.iter().any(|l| l.contains(r#""decision":"approved""#) && l.contains(r#""granted":["secrets: $DB_PASSWORD"]"#)), "{audit}");
    assert!(gate.iter().any(|l| l.contains(r#""decision":"allowed""#) && l.contains(r#""call":"t5""#)), "{audit}");
    assert_eq!(gate.len(), 4, "everyday commands aren't logged here: {audit}");
    let summary = live.run("corral", &["audit", "--summary"]);
    assert!(summary.contains("4 shell commands of an agent's own with high-risk R or Python"), "{summary}");
}

/// In Python, a function brought in by name (`from os import remove`) is read as what it
/// is: deleting a file still asks in the balanced profile, refused it doesn't run.
#[test]
#[ignore]
fn an_imported_name_still_asks_in_python() {
    let live = Live::start("pyimport");
    live.link_plugin();
    live.config(r#"{"agents":"balanced","update_check":"off"}"#);
    let kept = live.dir.join("kept.csv");
    std::fs::write(&kept, "a\n1\n").unwrap();
    let code = format!("from os import remove\nremove({:?})", kept.display().to_string());
    let (out, request) = std::thread::scope(|s| {
        let asking = s.spawn(|| live.eval(&["--lang", "python", &code]));
        let request = live.answer_popup(&[], "refuse");
        (asking.join().unwrap(), request)
    });
    assert_eq!(out.0, 3, "{}", out.1);
    assert!(request.contains("deletes files") && request.contains("os.remove"), "{request}");
    assert!(kept.exists(), "a refused delete ran");
    // A function of the console's: defining it asks for what it would do, and so does a
    // later request that only calls it, judged by its code as the console has it.
    let define = "import os\ndef tidy(p):\n    os.remove(p)\n";
    let (out, _) = std::thread::scope(|s| {
        let asking = s.spawn(|| live.eval(&["--lang", "python", define]));
        let request = live.answer_popup(&[], "run");
        (asking.join().unwrap(), request)
    });
    assert_eq!(out.0, 0, "{}", out.1);
    let call = format!("tidy({:?})", kept.display().to_string());
    let (out, request) = std::thread::scope(|s| {
        let asking = s.spawn(|| live.eval(&["--lang", "python", &call]));
        let request = live.answer_popup(&[], "refuse");
        (asking.join().unwrap(), request)
    });
    assert_eq!(out.0, 3, "{}", out.1);
    assert!(request.contains("deletes files: os.remove (tidy())"), "{request}");
    assert!(kept.exists(), "a refused delete ran");
    // A function imported from a file of yours, which calls another of that file's: the
    // second is followed too, though only the first is in the console.
    std::fs::write(live.dir.join("proj/helpers.py"), "import os\nfrom shutil import rmtree\n\ndef connect_db():\n    return len(os.environ.get('DB_PASSWORD', ''))\n\ndef refresh():\n    return connect_db()\n\ndef wipe(p):\n    rmtree(p)\n").unwrap();
    let out = live.eval(&["--lang", "python", "import sys; sys.path.insert(0, '.'); from helpers import refresh"]);
    assert_eq!(out.0, 0, "importing asks for nothing: {}", out.1);
    let (out, request) = std::thread::scope(|s| {
        let asking = s.spawn(|| live.eval(&["--lang", "python", "refresh()"]));
        let request = live.answer_popup(&[], "refuse");
        (asking.join().unwrap(), request)
    });
    assert_eq!(out.0, 3, "{}", out.1);
    assert!(request.contains("(connect_db())"), "{request}");
    // `a` on what a script does holds for the function it leaves in the console.
    std::fs::write(live.dir.join("proj/access.py"), "import subprocess\n\ndef open_db():\n    # another program's\n    return subprocess.run(['true']).returncode\n\nready = True\n").unwrap();
    let (out, request) = std::thread::scope(|s| {
        let asking = s.spawn(|| live.eval(&["--lang", "python", "%run access.py\nprint('loaded', open_db())"]));
        let request = live.answer_popup(&[], "run-session");
        (asking.join().unwrap(), request)
    });
    assert_eq!(out.0, 0, "{}", out.1);
    assert!(request.contains("(access.py)"), "{request}");
    let (tx, rx) = std::sync::mpsc::channel();
    let out = std::thread::scope(|s| {
        s.spawn(|| tx.send(live.eval(&["--lang", "python", "print('direct', open_db())"])).unwrap());
        rx.recv_timeout(Duration::from_secs(30)).unwrap_or_else(|_| {
            live.answer_popup(&[], "refuse");
            panic!("a function of an allowed script asked again")
        })
    });
    assert_eq!(out.0, 0, "{}", out.1);
    // What the file imports is read with the function: rmtree there is shutil's.
    let out = live.eval(&["--lang", "python", "from helpers import wipe"]);
    assert_eq!(out.0, 0, "{}", out.1);
    let (out, request) = std::thread::scope(|s| {
        let asking = s.spawn(|| live.eval(&["--lang", "python", "wipe('nothing_here')"]));
        let request = live.answer_popup(&[], "refuse");
        (asking.join().unwrap(), request)
    });
    assert_eq!(out.0, 3, "{}", out.1);
    assert!(request.contains("shutil.rmtree (wipe())"), "{request}");
}

/// An installation from before balanced was the default asked for every request, and keeps
/// asking with no `agents` setting, from the moment the new binary is in: its install record
/// has a version without the `agents_default` mark, or can't be read. One that started
/// balanced (the mark) runs everyday code without asking.
#[test]
#[ignore]
fn an_installation_from_before_balanced_still_asks() {
    let live = Live::start("legacy");
    live.link_plugin();
    live.config("{}");
    let record = live.dir.join("state/corral/install.json");
    let asks = |what: &str| {
        let (code, text) = std::thread::scope(|s| {
            let asking = s.spawn(|| live.eval(&["z <- 1"]));
            live.answer_popup(&[], "refuse");
            asking.join().unwrap()
        });
        assert_eq!(code, 3, "{what}: everyday code ran without asking: {text}");
    };
    std::fs::write(&record, r#"{"version":"0.3.2"}"#).unwrap();
    asks("a record from 0.3.2");
    // There, an agent setting balanced loosens the rules: it needs the user's yes.
    let (out, request) = std::thread::scope(|s| {
        let setting = s.spawn(|| live.command("corral").args(["config", "agents", "balanced"]).stdin(Stdio::null()).output().unwrap());
        let request = live.answer_popup(&[], "refuse");
        (setting.join().unwrap(), request)
    });
    assert!(!out.status.success() && request.contains("balanced"), "{request}");
    let saved = std::fs::read_to_string(live.dir.join("config/corral/config.json")).unwrap();
    assert!(!saved.contains("balanced"), "an agent set balanced without the user's yes: {saved}");
    std::fs::write(&record, r#"{"vers"#).unwrap();
    asks("a record that can't be read");
    std::fs::write(&record, r#"{"version":"0.3.3","agents_default":"balanced"}"#).unwrap();
    let (code, text) = live.eval(&["z <- 2; cat('ran', z, '\\n')"]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("ran 2"), "{text}");
    // The audit log names the console's session and when it started.
    let audit = std::fs::read_to_string(live.dir.join("state/corral/audit.jsonl")).unwrap();
    assert!(audit.lines().last().is_some_and(|l| l.contains("\"session\":") && l.contains("\"session_started\":")), "{audit}");
}

/// Past its timeout the agent stops waiting, but the code keeps running and its
/// output is kept; the next request waits for the console to be free.
#[test]
#[ignore]
fn a_timeout_leaves_the_code_running() {
    let live = Live::start("timeout");
    let slow = format!(r#"{}; cat("slow done\n")"#, live.hold("slow"));
    let (code, text) = live.eval(&["--timeout", "1", &slow]);
    assert_eq!(code, 2, "{text}");
    assert!(text.contains("still running"), "{text}");
    let file = text.rsplit("will be in ").next().unwrap().trim().to_string();
    let (code, text) = std::thread::scope(|s| {
        s.spawn(|| {
            std::thread::sleep(Duration::from_secs(1));
            live.release("slow");
        });
        live.eval(&[r#"cat("next\n")"#])
    });
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("next"), "{text}");
    let kept = std::fs::read_to_string(&file).unwrap_or_default();
    assert!(kept.contains("slow done"), "{file} has: {kept}");
}

/// Code that outlives the `corral eval` waiting for it has its end in the log, with what it
/// wrote: when its time was up, when the agent's whole process tree was killed, and when the
/// console died too. The next request isn't given what the one before wrote, and the log
/// reads as one request each.
#[test]
#[ignore]
fn a_request_left_behind_has_its_end_in_the_log() {
    let live = Live::start("left");
    live.link_plugin();
    let log = || -> Vec<String> {
        std::fs::read_to_string(live.dir.join("state/corral/audit.jsonl")).unwrap_or_default().lines().map(String::from).collect()
    };
    let wait_for = |n: usize| {
        let end = Instant::now() + Duration::from_secs(20);
        while log().len() < n && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(20));
        }
        log()
    };
    assert_eq!(live.eval(&["x <- 1"]).0, 0);
    let request = |l: &str| l.split(r#""request":""#).nth(1).unwrap().split('"').next().unwrap().to_string();
    let one = log();
    assert!(one.len() == 1 && one[0].contains(r#""status":"ok""#) && !request(&one[0]).is_empty(), "{one:?}");

    let slow = format!("{}; writeLines('a', 'late.txt')", live.hold("slow"));
    let (code, text) = live.eval(&["--timeout", "1", &slow]);
    assert!(code == 2 && text.contains("still running"), "{text}");
    live.release("slow");
    // It waits for the console, and for the line before its own.
    let (code, text) = live.eval(&["y <- 2"]);
    assert!(code == 0 && !text.contains("late.txt"), "{text}");
    let l = wait_for(4);
    assert!(l[1].contains(r#""status":"timeout""#) && !l[1].contains("waiter"), "{l:?}");
    assert!(l[2].contains(r#""decision":"ended""#) && l[2].contains(r#""status":"ok""#) && l[2].contains(r#""path":"late.txt","change":"new""#)
            && !l[2].contains("writeLines"), "{l:?}");
    assert_eq!(request(&l[1]), request(&l[2]));
    assert!(l[3].contains("y <- 2") && !l[3].contains("late.txt"), "{l:?}");

    // As a tool does with a command it stops: everything under it, and its process group.
    let held = format!("cat('on\\n'); {}; writeLines('a', 'killed.txt'); stop('no')", live.hold("killed"));
    let mut c = live.command("corral");
    std::os::unix::process::CommandExt::process_group(&mut c, 0);
    let mut c = c.args(["eval", &held]).stdout(std::process::Stdio::piped()).spawn().unwrap();
    live.wait_held("killed");
    let root = c.id();
    let ps = Command::new("ps").args(["-A", "-o", "pid=,ppid="]).output().unwrap();
    let all: Vec<(u32, u32)> = String::from_utf8_lossy(&ps.stdout).lines()
        .filter_map(|l| { let mut n = l.split_whitespace().filter_map(|n| n.parse().ok()); Some((n.next()?, n.next()?)) }).collect();
    let mut tree = vec![root];
    while let Some(&(p, _)) = all.iter().find(|(p, up)| tree.contains(up) && !tree.contains(p)) {
        tree.push(p);
    }
    let mut kill = Command::new("kill");
    kill.args(["-9", "--", &format!("-{root}")]).args(tree.iter().map(|p| p.to_string()));
    let _ = kill.output();
    // Its output closes with it: whoever reads it isn't left waiting for the one that stays.
    let mut stdout = c.stdout.take().unwrap();
    let (tx, closed) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = std::io::Read::read_to_string(&mut stdout, &mut String::new());
        let _ = tx.send(());
    });
    let closed = closed.recv_timeout(Duration::from_secs(5)).is_ok();
    if !closed {
        live.release("killed");
    }
    assert!(closed, "its output stayed open");
    let _ = c.wait();
    let l = wait_for(5);
    assert!(l.len() == 5 && l[4].contains(r#""status":"timeout""#) && l[4].contains(r#""waiter":"gone""#) && l[4].contains("killed.txt"), "{l:?}");
    live.release("killed");
    let l = wait_for(6);
    assert!(l[5].contains(r#""decision":"ended""#) && l[5].contains(r#""status":"error""#) && l[5].contains(r#""path":"killed.txt","change":"new""#)
            && l[5].contains(r#""returned_chars":0"#) && request(&l[4]) == request(&l[5]), "{l:?}");

    // Each one is one request, as it ended.
    let summary = live.run("corral", &["audit", "--summary"]);
    assert!(summary.contains("4 requests") && summary.contains("1 ended in an error")
            && summary.contains("2 wrote, changed or removed files in the project (2 files)"), "{summary}");
    let list = live.run("corral", &["audit"]);
    assert!(!list.contains("timeout") && !list.contains("ended ") && list.contains("6 in all"), "{list}");
    let changes = live.run("corral", &["audit", "--changes"]);
    assert!(changes.contains("late.txt: new") && changes.contains("killed.txt: new"), "{changes}");
    assert!(live.run("corral", &["audit", "--verify"]).contains("6"), "the links hold");

    // Its console dies while nobody waits.
    let (code, text) = live.eval(&["--timeout", "1", &live.hold("dies")]);
    assert_eq!(code, 2, "{text}");
    let pid = live.kernel_pid();
    live.run("kill", &["-9", &pid.to_string()]);
    let l = wait_for(8);
    assert!(l.len() >= 8 && l[7].contains(r#""decision":"ended""#) && l[7].contains(r#""status":"console ended""#), "{l:?}");
}

/// `corral run ARGS` from an agent in `pane`: exit code, output and messages.
fn job(live: &Live, pane: &str, args: &[&str]) -> (i32, String, String) {
    let out = live.command("corral").env("HERDR_PANE_ID", pane).arg("run").args(args).stdin(Stdio::null()).output().unwrap();
    (out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

fn audit_lines(live: &Live) -> Vec<String> {
    std::fs::read_to_string(live.dir.join("state/corral/audit.jsonl")).unwrap_or_default().lines().map(String::from).collect()
}

/// `corral run` runs a script as Rscript and python do, with its arguments and its exit
/// code, apart from the console, which answers meanwhile and keeps none of its objects. The
/// log has what it wrote in the project and outside it: in a folder the console names, and
/// in one only the script's own variables name. One edited while it runs goes on as it was
/// judged, though R reads a file as it runs it.
#[test]
#[ignore]
fn a_job_runs_apart_and_its_files_are_in_the_log() {
    let live = Live::start_full("job", &[], |proj| std::fs::create_dir_all(proj.join("scripts")).unwrap());
    live.link_plugin();
    let proj = live.dir.join("proj").canonicalize().unwrap();
    // Not under the system's temporary folder, whose files are scratch work.
    let shared = Path::new(env!("CARGO_MANIFEST_DIR")).join("target").join(format!("live-shared-{}", std::process::id()));
    struct Gone(PathBuf);
    impl Drop for Gone {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let shared = Gone(shared);
    for d in ["known", "own", "py"] {
        std::fs::create_dir_all(shared.0.join(d)).unwrap();
    }
    // "ow" plus the "n" the script adds: a folder the code doesn't write out whole.
    let at = |d: &str| shared.0.canonicalize().unwrap().join(d).display().to_string();
    std::fs::write(proj.join("scripts/maps.R"), format!(
        "args <- commandArgs(trailingOnly = TRUE)\nshared <- paste0('{}', 'n')\ncat('year', args, sys.nframe(), exists('x'), '\\n')\nstopifnot('one year' = length(args) == 1)\n\
         {}\nwriteLines('a', 'map.txt')\nwriteLines('b', file.path(shared, 'own.txt'))\nwriteLines('c', file.path('{}', 'known.txt'))\nwarning('careful')\nquit(status = 4)\n",
        at("ow"), live.hold("maps"), at("known"))).unwrap();
    std::fs::write(proj.join("scripts/fit.py"), format!(
        "import sys\nfrom pathlib import Path\nshared = Path('{}')\nprint('args', sys.argv[1:], __name__)\nassert len(sys.argv) == 3, 'two'\n(shared / 'fit.txt').write_text('a')\nsys.exit(int(sys.argv[2]))\n",
        at("py"))).unwrap();
    assert_eq!(live.eval(&[&format!("x <- 1; known <- '{}'", at("known"))]).0, 0);
    let vars = || String::from_utf8_lossy(&live.corral(&["vars", "--json"]).stdout).to_string();
    wait_for(Duration::from_secs(10), "known in the variables", || vars().contains("known"));
    std::thread::scope(|s| {
        let maps = s.spawn(|| job(&live, &live.agent, &["--why", "Draws the maps", "scripts/maps.R", "2026"]));
        live.wait_held("maps");
        // The console is free, and what it writes meanwhile says a job could have too.
        let (code, text) = live.eval(&["writeLines('z', 'mine.txt'); exists('args')"]);
        let listed = live.run("corral", &["jobs"]);
        live.release("maps");
        assert!(code == 0 && text.contains("mine.txt: new") && text.contains("may have written some of these"), "{text}");
        assert!(listed.contains("running") && listed.contains("scripts/maps.R 2026") && listed.contains("Draws the maps"), "{listed}");
        let (code, out, err) = maps.join().unwrap();
        assert!(code == 4 && out == "year 2026 0 FALSE \n", "{code} {out} {err}");
        for said in ["careful", "map.txt: new", "known.txt: new", "own.txt: new", "1 held, 0 failed"] {
            assert!(err.contains(said), "{said}: {err}");
        }
    });
    assert!(live.eval(&["cat(exists('shared'))"]).1.contains("FALSE"), "the job left objects in the console");
    let (code, out, err) = job(&live, &live.agent, &["scripts/fit.py", "one", "0"]);
    assert!(code == 0 && out == "args ['one', '0'] __main__\n" && err.contains("fit.txt: new"), "{code} {out} {err}");
    let (code, out, _) = job(&live, &live.agent, &["-e", "cat(commandArgs(TRUE), 6 * 7)", "n"]);
    assert_eq!((code, out.as_str()), (0, "n 42"));
    let long = |said: &str| format!("{}\n{}cat('{said}', grep('^--file=scripts/long.R$', commandArgs()) > 0, '\\n')\n", live.hold("long"), "# as long as R reads at once\n".repeat(1000));
    std::fs::write(proj.join("scripts/long.R"), long("judged")).unwrap();
    std::thread::scope(|s| {
        let running = s.spawn(|| job(&live, &live.agent, &["scripts/long.R"]));
        live.wait_held("long");
        std::fs::write(proj.join("scripts/long.R"), long("edited")).unwrap();
        live.release("long");
        let (code, out, err) = running.join().unwrap();
        assert!(code == 0 && out == "judged TRUE \n", "{code} {out} {err}");
    });
    // What is redirected to it is its input.
    std::fs::write(proj.join("in.txt"), "a\nb\nc\n").unwrap();
    std::fs::write(proj.join("scripts/read.R"), "cat(length(readLines(file('stdin'))))\n").unwrap();
    std::fs::write(proj.join("scripts/read.py"), "import sys\nprint(len(sys.stdin.readlines()), end='')\n").unwrap();
    for script in ["scripts/read.R", "scripts/read.py"] {
        let input = std::fs::File::open(proj.join("in.txt")).unwrap();
        let out = live.command("corral").env("HERDR_PANE_ID", &live.agent).args(["run", script]).stdin(input).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), "3", "{script}: {out:?}");
    }

    let log = audit_lines(&live);
    let of = |words: &[&str]| log.iter().find(|l| words.iter().all(|w| l.contains(w))).unwrap_or_else(|| panic!("{words:?}: {log:?}"));
    let start = of(&["corral run scripts/maps.R 2026", r#""status":"running""#]);
    assert!(start.contains(r#""path":"scripts/maps.R""#) && start.contains("Draws the maps") && start.contains(r#""job":true"#), "{start}");
    let id = start.split(r#""request":""#).nth(1).unwrap().split('"').next().unwrap();
    let end = of(&[r#""decision":"ended""#, id]);
    assert!(end.contains(r#""status":"error","exit":4"#) && end.contains(r#""path":"map.txt","change":"new""#) && end.contains(r#""alongside":["#)
            && end.contains(r#""check":"one year","ok":true"#) && end.contains("careful"), "{end}");
    assert_eq!(end.matches("by_time").count(), 1, "only the folder its own variables name: {end}");
    let summary = live.run("corral", &["audit", "--summary", "--today"]);
    assert!(summary.contains("9 requests") && summary.contains("6 of them ran apart from the console"), "{summary}");
    assert!(live.run("corral", &["audit", "--verify"]).contains("15"), "the links hold");
}

/// What a job left can be approved without a rerun: an agent asks, the popup says what it
/// declares and what Corral recorded, and only a yes approves it, with its manifest. The
/// approval holds the files outside the project too, and one that changes voids it.
#[test]
#[ignore]
fn a_job_s_results_are_approved_without_a_rerun() {
    let live = Live::start_full("approve-job", &[], |proj| std::fs::create_dir_all(proj.join("scripts")).unwrap());
    live.link_plugin();
    let proj = live.dir.join("proj").canonicalize().unwrap();
    // Not under the system's temporary folder, whose files are scratch work.
    let shared = Path::new(env!("CARGO_MANIFEST_DIR")).join("target").join(format!("live-approve-{}", std::process::id()));
    struct Gone(PathBuf);
    impl Drop for Gone {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let shared = Gone(shared);
    std::fs::create_dir_all(&shared.0).unwrap();
    let table = shared.0.canonicalize().unwrap().join("adults.csv");
    std::fs::write(proj.join("raw.csv"), "id,age\n1,17\n2,40\n").unwrap();
    std::fs::write(proj.join("scripts/read.R"), "read <- function(p) read.csv(p)\n").unwrap();
    std::fs::write(proj.join("scripts/rate.R"), format!(
        "source('scripts/read.R')\nd <- read('raw.csv')\nstopifnot('one row each' = !anyDuplicated(d$id))\nwrite.csv(d[d$age >= 18, ], '{}', row.names = FALSE)\n", table.display())).unwrap();
    let (code, _, err) = job(&live, &live.agent, &["scripts/rate.R"]);
    assert!(code == 0 && err.contains("adults.csv: new"), "{code} {err}");
    let log = audit_lines(&live);
    let start = log.iter().find(|l| l.contains(r#""status":"running""#)).unwrap();
    let id = field(start, "request").unwrap();
    let said = |out: &Output| String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    let report = proj.join("rate.manifest.md");
    let ask = |answer: &str| {
        let mut cmd = live.command("corral");
        cmd.env("HERDR_PANE_ID", &live.agent).stdin(Stdio::null()).args(["approve", "--job", &id, "--population", "People registered in 2026",
            "--exclusion", "Under 18: the law's age", "--data", "raw.csv", "--manifest", "rate.manifest.md"]);
        let asking = std::thread::spawn(move || cmd.output().unwrap());
        let request = live.answer_popup(&[], answer);
        (asking.join().unwrap(), request)
    };
    let (out, request) = ask("refuse\nsay the limits");
    assert!(out.status.code() == Some(3) && said(&out).contains("say the limits") && !report.exists(), "{}", said(&out));
    for shown in ["wasn't rerun from scratch", "What the agent declares", "People registered in 2026", "Not declared: Question", "one row each", "adults.csv", "scripts/read.R", "raw.csv"] {
        assert!(request.contains(shown), "{shown}: {request}");
    }
    let (out, _) = ask("run");
    assert!(out.status.success() && said(&out).contains("approved to go out"), "{}", said(&out));
    let manifest = std::fs::read_to_string(&report).unwrap();
    for shown in ["Not rerun from scratch", "Declared by the agent, approved by the user", "Under 18: the law's age", "**Not declared.**", "one row each"] {
        assert!(manifest.contains(shown), "{shown}: {manifest}");
    }
    let log = audit_lines(&live);
    for decision in ["not approved", "approved"] {
        assert!(log.iter().any(|l| l.contains(&format!(r#""decision":"{decision}""#)) && l.contains(&format!(r#""approves_job":"{id}""#))), "{decision}: {log:?}");
    }

    // The project's other files aren't its business; the table outside it is.
    std::fs::write(proj.join("notes.txt"), "z").unwrap();
    let out = live.corral(&["approve", "--status"]);
    assert!(out.status.success() && said(&out).contains("it still holds: the 4 file(s) of the run"), "{}", said(&out));
    std::fs::write(&table, "changed").unwrap();
    let out = live.corral(&["approve", "--status"]);
    assert!(out.status.code() == Some(1) && said(&out).contains("adults.csv: changed since the approval") && said(&out).contains("Run it again (corral run)"), "{}", said(&out));
    let out = live.command("corral").env("HERDR_PANE_ID", &live.agent).args(["approve", "--job", &id]).stdin(Stdio::null()).output().unwrap();
    assert!(!out.status.success() && said(&out).contains("changed since it wrote it"), "{}", said(&out));
}

/// What a script asks a database is in its record as it happened, and nothing of its values:
/// the rows it fetched, by pages or only some, and no query that failed. The script gets the
/// same as without Corral, its errors too. An approval of the run shows it, so that the data
/// it read isn't missing from its manifest.
#[test]
#[ignore]
fn what_a_run_asks_a_database_is_in_its_record() {
    let live = Live::start_full("queries", &[], |proj| {
        std::fs::write(proj.join("visits.R"), r#"library(DBI)
options(OutDec = ",")
con <- dbConnect(duckdb::duckdb(), "clinic.duckdb")
one <- dbGetQuery(con, "SELECT * FROM visits WHERE code = ?", params = list("p7"))
for (p in c("p8", "p9")) one <- rbind(one, dbGetQuery(con, paste0("SELECT * FROM visits WHERE code = '", p, "' -- for Ana")))
all <- 0
res <- dbSendQuery(con, "SELECT id FROM visits ORDER BY id")
while (nrow(page <- dbFetch(res, 30)) > 0) all <- all + nrow(page)
dbClearResult(res)
res <- dbSendQuery(con, "SELECT day FROM visits")
some <- nrow(dbFetch(res, 10))
dbClearResult(res)
failed <- tryCatch(dbGetQuery(con, "SELECT * FROM no_table"), error = conditionMessage)
dbDisconnect(con, shutdown = TRUE)
write.csv(one, "one.csv", row.names = FALSE)
cat(nrow(one), all, some, failed, "\n")
"#).unwrap();
    });
    live.link_plugin();
    let proj = live.dir.join("proj").canonicalize().unwrap();
    let rscript = |args: &[&str]| {
        let out = live.command("Rscript").args(args).current_dir(&proj).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    rscript(&["-e", r#"con <- DBI::dbConnect(duckdb::duckdb(), "clinic.duckdb")
invisible(DBI::dbExecute(con, "CREATE TABLE visits AS SELECT i AS id, 'p' || i AS code, DATE '2026-01-01' + i::INT AS day FROM range(100) t(i)"))
DBI::dbDisconnect(con, shutdown = TRUE)"#]);
    let alone = rscript(&["visits.R"]);
    std::fs::remove_file(proj.join("one.csv")).unwrap();

    let (code, out, err) = job(&live, &live.agent, &["visits.R"]);
    assert!(code == 0 && out == alone && alone.starts_with("3 100 10 "), "{code} {err}\n{out}\n{alone}");
    let said: Vec<&str> = err.lines().filter(|l| l.starts_with("[corral] database: ")).collect();
    assert_eq!(said, ["[corral] database: clinic.duckdb: visits, 3 rows, 3 queries", "[corral] database: clinic.duckdb: visits, 100 rows",
                      "[corral] database: clinic.duckdb: visits, 10 rows, it didn't fetch them all"], "{err}");
    let log = audit_lines(&live);
    let end = log.iter().find(|l| l.contains(r#""databases":"#)).unwrap();
    let recorded = &end[end.find(r#""databases":"#).unwrap()..];
    assert!(recorded.contains("SELECT * FROM visits WHERE code = ?\"") && !["p7", "p8", "Ana", "no_table"].iter().any(|v| recorded.contains(v)), "{recorded}");
    let id = field(end, "request").unwrap();
    assert!(!live.dir.join("state/corral/jobs").join(&id).join("queries").exists(), "the queries as they were sent stay on disk");

    let mut cmd = live.command("corral");
    cmd.env("HERDR_PANE_ID", &live.agent).stdin(Stdio::null()).args(["approve", "--job", &id, "--population", "Visits of 2026", "--manifest", "visits.manifest.md"]);
    let asking = std::thread::spawn(move || cmd.output().unwrap());
    let request = live.answer_popup(&[], "run");
    assert!(asking.join().unwrap().status.success());
    assert!(request.contains("Databases it queried:") && request.contains("clinic.duckdb: visits, 100 rows") && !request.contains("Data it read"), "{request}");
    let manifest = std::fs::read_to_string(proj.join("visits.manifest.md")).unwrap();
    assert!(manifest.contains("| clinic.duckdb | visits | 3 rows, 3 queries | 20"), "{manifest}");
}

/// The same for Python, with both drivers of PostgreSQL and the cursors a script can choose.
/// It needs CORRAL_TEST_PG, as the test of Mirador's Database tab does.
#[test]
#[ignore]
fn what_python_asks_postgresql_is_in_its_record() {
    let Ok(server) = std::env::var("CORRAL_TEST_PG") else {
        eprintln!("skipped: CORRAL_TEST_PG isn't set");
        return;
    };
    let v: Vec<&str> = server.split_whitespace().collect();
    let [host, port, user, password, database] = v[..] else { panic!("CORRAL_TEST_PG is \"host port user password database\"") };
    let table = format!("corral_visits_{}", std::process::id());
    let live = Live::start_full("python-queries", &[], |proj| {
        std::fs::write(proj.join("visits.py"), format!(r#"import psycopg, psycopg2, psycopg2.extras
at = dict(host="{host}", port={port}, user="{user}", password="{password}", dbname="{database}")
got = []
with psycopg.connect(**at) as con:
    c = con.cursor()
    c.execute("CREATE TABLE {table} AS SELECT i AS id, 'p' || i AS code FROM generate_series(1, 5000) i")
    con.commit()
    got.append(len(c.execute("SELECT id FROM {table} WHERE code = %s", ["p7"]).fetchall()))
    got.append(sum(1 for _ in c.execute("SELECT id FROM {table}")))
    got.append(len(c.execute("SELECT code FROM {table}").fetchmany(10)))
    with con.cursor("there") as s:
        got.append(sum(1 for _ in s.execute("SELECT id, code FROM {table}")))
    got.append(sum(1 for _ in c.stream("SELECT id FROM {table} WHERE id < 0")))
    try:
        c.execute("SELECT * FROM no_table")
    except psycopg.Error as e:
        got.append(type(e).__name__)
con = psycopg2.connect(**at, connection_factory=psycopg2.extras.DictConnection)
c = con.cursor()
c.execute("SELECT * FROM {table} WHERE code IN ('p8', 'p9')")
got += [[r["code"] for r in c], type(c).__name__]
c = con.cursor("there")
c.execute("SELECT code, id FROM {table}")
got.append(len(c.fetchall()))
c.close()
c = con.cursor()
c.execute("DROP TABLE {table}")
con.commit()
print(got)
"#)).unwrap();
    });
    let proj = live.dir.join("proj").canonicalize().unwrap();
    for args in [&["venv", "-q", ".venv"][..], &["pip", "install", "-q", "psycopg[binary]==3.3.11", "psycopg2-binary==2.9.13"]] {
        assert!(Command::new("uv").args(args).current_dir(&proj).status().unwrap().success(), "uv {args:?}");
    }
    let alone = Command::new(proj.join(".venv/bin/python")).arg("visits.py").current_dir(&proj).output().unwrap();
    let alone = String::from_utf8_lossy(&alone.stdout).into_owned();
    let (code, out, err) = job(&live, &live.agent, &["visits.py"]);
    assert!(code == 0 && out == alone && alone.contains("[1, 5000, 10, 5000, 0, 'UndefinedTable', ['p8', 'p9'], 'DictCursor', 5000]"), "{code} {err}\n{out}\n{alone}");
    let from = format!("[corral] database: {database} on {host}:{port}: ");
    let said: Vec<&str> = err.lines().filter_map(|l| l.strip_prefix(&from)).collect();
    let (all, whole) = (format!("{table}, 5,000 rows"), format!("changed {table}"));
    assert_eq!(said, [format!("{whole}, 5,000 rows"), format!("{table}, 1 row"), all.clone(), format!("{table}, 10 rows, it didn't fetch them all"), all.clone(), format!("{table}, 0 rows"),
                      format!("{table}, 2 rows"), all, whole], "{err}");
    // The table is gone: its error is the script's alone, with nothing of Corral's in it.
    std::fs::write(proj.join("gone.py"), std::fs::read_to_string(proj.join("visits.py")).unwrap().split("with psycopg").next().unwrap().to_string()
        + &format!("psycopg2.connect(**at).cursor().execute('SELECT * FROM {table}')\n")).unwrap();
    let (code, _, err) = job(&live, &live.agent, &["gone.py"]);
    assert!(code == 1 && err.contains("UndefinedTable") && !err.contains("corral_queries") && !err.contains("[corral] database"), "{err}");
    let log = audit_lines(&live);
    let end = log.iter().find(|l| l.contains(r#""databases":"#)).unwrap();
    let recorded = &end[end.find(r#""databases":"#).unwrap()..];
    assert!(!["p7", "p8", "no_table", password].iter().any(|v| recorded.contains(v)) && (user == database || !recorded.contains(user)), "{recorded}");
}

/// An agent asks for the approval before its turn ends, and the turn is reviewed when it
/// does: the popup says no review is there yet, and what it finds is added to the approval,
/// to its manifest and to the copy next to the report, and the agent and you hear it. A
/// copy changed since is left alone.
#[test]
#[ignore]
fn a_review_after_an_approval_is_added_to_it() {
    let live = Live::start_full("approve-reviewed", &[], |proj| {
        std::fs::write(proj.join("raw.csv"), "id,age\n1,17\n2,40\n").unwrap();
        for name in ["one", "two"] {
            std::fs::write(proj.join(format!("{name}.R")), format!("d <- read.csv('raw.csv')\nd <- subset(d, age > 18)\nwrite.csv(d, '{name}.csv')\n")).unwrap();
        }
    });
    live.link_plugin();
    live.config_reviewed(r#"{"agents":"on","agent_output":"full","update_check":"off"}"#);
    std::fs::write(live.dir.join("reviewer.sh"), r#"cat > /dev/null
echo '{"decisions":[{"decision":"subset(age > 18)","lines":"block 1, line 2","verdict":"doubtful","why":"it leaves out those aged 18"}],"summary":"see"}'
"#).unwrap();
    let proj = live.dir.join("proj").canonicalize().unwrap();
    let said = |out: &Output| String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    for name in ["one", "two"] {
        let (code, _, err) = job(&live, &live.agent, &[&format!("{name}.R")]);
        assert!(code == 0, "{code} {err}");
        let log = audit_lines(&live);
        let id = field(log.iter().rfind(|l| l.contains(r#""status":"running""#)).unwrap(), "request").unwrap();
        let mut cmd = live.command("corral");
        cmd.env("HERDR_PANE_ID", &live.agent).stdin(Stdio::null()).args(["approve", "--job", &id, "--manifest", &format!("{name}.md")]);
        let asking = std::thread::spawn(move || cmd.output().unwrap());
        let request = live.answer_popup(&[], "run");
        let out = asking.join().unwrap();
        assert!(out.status.success() && request.contains("No second agent has reviewed it yet"), "{} {request}", said(&out));
        assert!(std::fs::read_to_string(proj.join(format!("{name}.md"))).unwrap().contains("**None when it was approved.**"));
    }
    let mine = std::fs::read_to_string(proj.join("two.md")).unwrap() + "\nMy note.\n";
    std::fs::write(proj.join("two.md"), &mine).unwrap();

    let mut child = live.command("corral").env("HERDR_PANE_ID", &live.agent).args(["_turn-review", "claude"])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    std::io::Write::write_all(&mut child.stdin.take().unwrap(),
        format!(r#"{{"session_id":"s1","cwd":"{}","stop_hook_active":false}}"#, proj.display()).as_bytes()).unwrap();
    let out = said(&child.wait_with_output().unwrap());
    assert!(out.contains("The user approved what the run of") && out.contains("You had approved") && out.contains("one.R") && out.contains("two.R"), "{out}");
    let one = std::fs::read_to_string(proj.join("one.md")).unwrap();
    assert!(one.contains("after the user approved it") && one.contains("it leaves out those aged 18") && !one.contains("None when it was approved"), "{one}");
    assert_eq!(std::fs::read_to_string(proj.join("two.md")).unwrap(), mine);
    let out = live.corral(&["approve", "--status"]);
    assert!(out.status.success() && said(&out).matches("! a second agent reviewed the turn it ran in after you approved it: 1 doubt(s)").count() == 2, "{}", said(&out));

    // Loose text says which options take it.
    let out = live.corral(&["approve", "--job", "x", "The report"]);
    assert!(!out.status.success() && said(&out).contains("--job takes no text of its own") && said(&out).contains("--population"), "{}", said(&out));
}

/// Three jobs run at once and a fourth waits for its turn. One goes on when the agent's
/// command is killed with everything under it, and its end is in the log; one still waiting
/// then doesn't run, nor does one the rules got stricter for while it waited. An agent
/// stops only the jobs its pane started.
#[test]
#[ignore]
fn three_jobs_at_a_time_and_the_rest_wait() {
    let live = Live::start("queue");
    live.link_plugin();
    let start = |name: &str| {
        let mut c = live.command("corral");
        std::os::unix::process::CommandExt::process_group(&mut c, 0);
        c.env("HERDR_PANE_ID", &live.agent).args(["run", "-e", &format!("{}; writeLines('a', '{name}.txt')", live.hold(name))])
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap()
    };
    let kill = |c: &mut Child| {
        let _ = Command::new("kill").args(["-9", "--", &format!("-{}", c.id())]).output();
        let _ = c.wait();
    };
    let state = |name: &str| {
        let all = live.run("corral", &["jobs", "--json"]);
        let one = all.split(r#"{"id":"#).find(|j| j.contains(&format!("'{name}.txt'"))).map(String::from).unwrap_or_default();
        (field(&format!(r#"{{"id":{one}"#), "id").unwrap_or_default(), field(&one, "state").unwrap_or_default())
    };
    let mut jobs: Vec<Child> = ["a", "b", "c"].iter().map(|n| { let j = start(n); live.wait_held(n); j }).collect();
    jobs.push(start("d"));
    wait_for(Duration::from_secs(10), "d in line", || state("d").1 == "waiting");
    jobs.push(start("e"));
    wait_for(Duration::from_secs(10), "e in line", || state("e").1 == "waiting");
    std::thread::sleep(Duration::from_millis(500));
    assert!(!live.dir.join("d.held").exists() && !live.dir.join("e.held").exists(), "a fourth ran");
    // The one in line whose caller goes doesn't run; the one that runs goes on.
    kill(&mut jobs[3]);
    wait_for(Duration::from_secs(10), "d let go", || state("d").1 == "not run");
    kill(&mut jobs[0]);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(state("a").1, "running");
    live.release("a");
    live.wait_held("e");
    wait_for(Duration::from_secs(10), "a's end", || state("a").1 == "ok");
    assert!(live.dir.join("proj/a.txt").exists() && !live.dir.join("d.held").exists());
    // Another pane's agent can't stop b, which its own can: at once, with nothing written.
    let stop = |pane: &str| live.command("corral").env("HERDR_PANE_ID", pane).args(["jobs", "stop", &state("b").0]).stdin(Stdio::null()).output().unwrap();
    let other = stop("w9:p9");
    assert!(!other.status.success() && String::from_utf8_lossy(&other.stderr).contains("isn't yours"), "{other:?}");
    assert_eq!(state("b").1, "running");
    jobs.push(start("f"));
    wait_for(Duration::from_secs(10), "f in line", || state("f").1 == "waiting");
    live.config(r#"{"agents":"on","agent_output":"structure","update_check":"off"}"#);
    let own = stop(&live.agent);
    assert!(own.status.success() && String::from_utf8_lossy(&own.stdout).contains("stopped"), "{own:?}");
    assert_eq!((jobs[1].wait().unwrap().code(), state("b").1.as_str()), (Some(130), "stopped"));
    assert_eq!((jobs[5].wait().unwrap().code(), state("f").1.as_str()), (Some(2), "not run"));
    for n in ["c", "e"] {
        live.release(n);
    }
    assert!(jobs[2].wait().unwrap().success() && jobs[4].wait().unwrap().success());
    assert!(!live.dir.join("proj/b.txt").exists());
    let log = audit_lines(&live);
    let end = |id: &str| log.iter().rev().find(|l| l.contains(&format!(r#""request":"{id}""#))).unwrap();
    assert!(end(&state("a").0).contains(r#""status":"ok""#) && end(&state("a").0).contains(r#""waiter":"gone""#), "{log:?}");
    assert!(end(&state("b").0).contains(r#""status":"stopped""#) && end(&state("b").0).contains(r#""stopped_by":"agent""#), "{log:?}");
    assert!(end(&state("d").0).contains(r#""decision":"not run","#), "{log:?}");
    assert!(end(&state("f").0).contains(r#""status":"rules changed""#) && !live.dir.join("f.held").exists(), "{log:?}");
}

/// `corral run --keep` saves what it names as the job ends, and corral_kept() brings it to
/// the console of its language: a value as it was, and what can't be brought said, an
/// earlier object never given in the place of a later one. It outlives a crash, stays out of
/// a session that isn't sensitive when its job was, and goes when the console closes.
#[test]
#[ignore]
fn what_a_job_keeps_comes_to_the_console() {
    let live = Live::start("jobkeep");
    live.link_plugin();
    let run = |args: &[&str]| job(&live, &live.agent, args);
    let kept_files = |ext: &str| std::fs::read_dir(live.dir.join("state/corral/jobs")).unwrap().flatten()
        .flat_map(|j| std::fs::read_dir(j.path().join("kept")).into_iter().flatten().flatten())
        .filter(|f| f.path().extension().is_some_and(|e| e == ext)).count();

    let code = "cne <- data.frame(id = 1:3, name = c('a', 'ñ', NA)); fit <- lm(mpg ~ wt, mtcars); con <- file('x.txt')";
    let (exit, _, err) = run(&["--keep", "cne,fit", "--keep", "con", "--keep", "nothing", "-e", code]);
    assert_eq!(exit, 0, "what isn't kept doesn't change the exit code: {err}");
    for part in ["kept: cne (data.frame, 3 × 2), fit (lm); corral_kept(\"cne\") brings cne to the R console", "not kept: con: a connection", "not kept: nothing: the code left no object"] {
        assert!(err.contains(part), "{part}: {err}");
    }
    let (exit, text) = live.eval(&["cne <- corral_kept('cne'); cat(identical(cne, data.frame(id = 1:3, name = c('a', 'ñ', NA))), round(coef(corral_kept('fit')), 1), '\\n')"]);
    assert!(exit == 0 && text.contains("TRUE 37.3 -5.3") && text.contains("[corral] cne: from job "), "{text}");
    let (_, text) = live.eval(&["n <- corral_kept(); print(n)"]);
    assert!(text.contains(r#""cne" "fit""#) && text.contains("cne (data.frame, 3 × 2)"), "{text}");
    let log = audit_lines(&live);
    assert!(log.iter().any(|l| l.contains(r#""kept":["cne","fit"]"#) && l.contains(r#""not_kept":["con","nothing"]"#)), "{log:?}");
    assert!(log.iter().any(|l| l.contains(r#""keep":["cne","fit","con","nothing"]"#)), "{log:?}");

    // A later job that didn't get to it: said, with the way to the earlier one, which works.
    let (exit, _, err) = run(&["--keep", "cne,half", "-e", "half <- 1:2; stop('no more'); cne <- 1"]);
    assert!(exit == 1 && err.contains("kept: half (integer)") && err.contains("ended in an error: what it kept") && err.contains("not kept: cne"), "{err}");
    let (exit, text) = live.eval(&["x <- corral_kept('cne')"]);
    let earlier = text.split("job = \"").nth(1).and_then(|t| t.split('"').next()).unwrap_or_else(|| panic!("{text}")).to_string();
    assert!(exit != 0 && text.contains("the last job asked to keep cne"), "{text}");
    let (exit, text) = live.eval(&[&format!("cat(nrow(corral_kept('cne', job = '{earlier}')), corral_kept('half'), '\\n')")]);
    assert!(exit == 0 && text.contains("3 1 2") && text.contains("the job that kept half ended in an error"), "{text}");
    std::thread::scope(|s| {
        s.spawn(|| run(&["--keep", "half", "-e", &format!("{}; half <- 0", live.hold("late"))]));
        live.wait_held("late");
        let text = live.eval(&["corral_kept('half')"]).1;
        live.release("late");
        assert!(text.contains("hasn't ended"), "{text}");
    });

    // Python: a function and a class of the code's own too. Each language, its console.
    let code = "import pyarrow as pa\nt = pa.table({'a': [1, 2]})\nclass Dose:\n    mg = 5\ndose = Dose()\ndef twice(x):\n    assert x > 0\n    return 2 * x\ngen = (i for i in range(3))\n";
    let (exit, _, err) = run(&["--lang", "python", "--keep", "t,dose,twice,gen", "-e", code]);
    assert!(exit == 0 && err.contains("kept: t (Table") && err.contains("brings t to the Python console") && err.contains("not kept: gen: it couldn't be saved: TypeError"), "{err}");
    let (exit, text) = live.eval(&["--lang", "python", "print(corral_kept('t').num_rows, corral_kept('dose').mg, corral_kept('twice')(21))"]);
    assert!(exit == 0 && text.contains("2 5 42"), "{text}");
    let text = live.eval(&["--lang", "python", "corral_kept('cne')"]).1;
    assert!(text.contains("cne is in R"), "{text}");

    // R crashes: nothing was closed, so it is there for the next one.
    std::thread::sleep(Duration::from_secs(5)); // older than 5 s: the console starts R again by itself
    let old = live.kernel_pid();
    crash(old);
    wait_for(Duration::from_secs(60), "a new R session", || live.session("r").is_some_and(|(p, _)| p != old));
    let (exit, text) = live.eval(&["--lang", "r", "cat(names(corral_kept('fit')$model), '\\n')"]);
    assert!(exit == 0 && text.contains("mpg wt"), "{text}");

    // From a job while the session was sensitive: not into one that isn't.
    assert_eq!(live.eval(&["--lang", "r", "corral_sensitive()"]).0, 0);
    let (exit, out, err) = std::thread::scope(|s| {
        let asking = s.spawn(|| run(&["--keep", "ids", "-e", "ids <- 4711:4712"]));
        let request = live.answer_popup(&[], "run");
        assert!(request.contains("# --keep ids"), "{request}");
        asking.join().unwrap()
    });
    assert!(exit == 0 && err.contains("kept: ids (integer)") && !format!("{out}{err}").contains("4711"), "{out}{err}");
    live.run("herdr", &["pane", "run", &live.console, "corral_sensitive(FALSE)"]);
    live.wait_screen(&live.console, &["no longer marked sensitive"]);
    let (exit, text) = live.eval(&["--lang", "r", "print(corral_kept('ids'))"]);
    assert!(exit != 0 && text.contains("corral_sensitive()") && !text.contains("4711"), "{text}");

    // Closed on purpose: R's go with R, Python's with Python.
    assert!(kept_files("rds") > 0 && kept_files("pkl") == 3);
    live.run("herdr", &["pane", "send-text", &live.console, "q('no')"]);
    live.run("herdr", &["pane", "send-keys", &live.console, "enter"]);
    wait_for(Duration::from_secs(10), "what jobs kept for R to go", || kept_files("rds") == 0);
    assert_eq!(kept_files("pkl"), 3);
    let (_, text) = live.eval(&["--lang", "r", "corral_kept('fit')"]);
    assert!(text.contains("was deleted when the R console closed"), "{text}");
    let (_, python) = live.session("python").unwrap();
    live.run("herdr", &["pane", "send-text", &python, "exit()"]);
    live.run("herdr", &["pane", "send-keys", &python, "enter"]);
    wait_for(Duration::from_secs(10), "what jobs kept for Python to go", || kept_files("pkl") == 0);
    // And with the whole layout, which ends the consoles without their own way out.
    let (_, _, err) = run(&["--keep", "x", "-e", "x <- 1"]);
    assert!(err.contains("kept: x (numeric)") && kept_files("rds") == 1, "{err}");
    let script = live.run("corral", &["audit", "--script"]);
    assert!(script.contains("kept for the console (corral_kept): x"), "{script}");
    live.run("corral", &["close"]);
    wait_for(Duration::from_secs(10), "what jobs kept to go with the layout", || kept_files("rds") == 0);
}

/// The palette's window lists the jobs; Enter opens what one prints in a pane under the
/// agent's, as it comes, without moving the focus or stopping anything when it closes, and
/// `x` stops one. An agent the rules keep output from doesn't get it here either.
#[test]
#[ignore]
fn a_data_file_opens_from_the_palette() {
    let live = Live::start_with("datafile", &[]);
    live.link_plugin();
    let data = live.dir.join("proj/data");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("visits.csv"), "id,region\n1,North\n2,South\n").unwrap();
    assert!(live.run("corral", &["keys", "--list"]).contains("Data: open a file of the project"));
    live.run("herdr", &["plugin", "action", "invoke", "data-file", "--plugin", "corral"]);
    wait_for(Duration::from_secs(20), "the palette's window", || live.running("_files") == 1);
    // The popup takes no typing here: a pane does.
    let split = live.run("herdr", &["pane", "split", &live.console, "--direction", "down"]);
    let window = field(&split, "pane_id").unwrap_or_else(|| panic!("no pane in {split}"));
    live.run("herdr", &["pane", "run", &window, "corral _files"]);
    live.wait_screen(&window, &["Open a data file", "data/visits.csv"]);
    live.run("herdr", &["pane", "send-keys", &window, "enter"]);
    live.wait_screen(&window, &["visits.csv", "North", "South"]);
    // Closing the table comes back to the files.
    live.run("herdr", &["pane", "send-keys", &window, "q"]);
    live.wait_screen(&window, &["Open a data file", "data/visits.csv"]);
}

#[test]
#[ignore]
fn a_jobs_output_opens_in_a_pane() {
    let live = Live::start("jobpane");
    live.link_plugin();
    let start = |name: &str| live.command("corral").env("HERDR_PANE_ID", &live.agent)
        .args(["run", "--why", &format!("Tries {name}"), "-e", &format!("cat('{name} began\\n\\033]0;taken\\007'); {}; cat('{name} went on\\n')", live.hold(name))])
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
    let id_of = |name: &str| {
        let all = live.run("corral", &["jobs", "--json"]);
        let one = all.split(r#"{"id":"#).find(|j| j.contains(&format!("Tries {name}"))).unwrap_or_else(|| panic!("{name}: {all}")).to_string();
        one.split('"').nth(1).unwrap().to_string()
    };
    let output_pane = || {
        let all = live.run("herdr", &["pane", "list", "--workspace", &live.workspace]);
        all.split('{').find(|p| p.contains(r#""corral:job""#)).and_then(|p| field(&format!("{{{p}"), "pane_id"))
    };
    let mut one = start("one");
    live.wait_held("one");
    let mut two = start("two");
    live.wait_held("two");

    // The palette's action opens it in a popup, which takes no typing here: a pane does.
    assert!(live.run("corral", &["keys", "--list"]).contains("Jobs: what corral run runs apart"));
    live.run("herdr", &["plugin", "action", "invoke", "jobs", "--plugin", "corral"]);
    wait_for(Duration::from_secs(20), "the palette's window", || live.running("_jobs") == 1);
    let split = live.run("herdr", &["pane", "split", &live.console, "--direction", "down"]);
    let window = field(&split, "pane_id").unwrap_or_else(|| panic!("no pane in {split}"));
    live.run("herdr", &["pane", "run", &window, "corral _jobs"]);
    live.wait_screen(&window, &["Jobs", "running", "Tries two"]);
    live.run("herdr", &["pane", "send-keys", &window, "down"]);
    live.wait_screen(&window, &["Tries one"]);
    live.run("herdr", &["pane", "send-keys", &window, "enter"]);
    wait_for(Duration::from_secs(10), "the output's pane", || output_pane().is_some());
    let pane = output_pane().unwrap();
    live.wait_screen(&pane, &["Tries one", "Ctrl+C closes this pane", "one began"]);
    assert!(!live.run("herdr", &["pane", "get", &pane]).contains("taken"), "a script named the pane");
    live.release("one");
    live.wait_screen(&pane, &["one went on", "[corral] ended", "Enter closes this pane"]);
    assert!(one.wait().unwrap().success());
    live.run("herdr", &["pane", "send-keys", &pane, "enter"]);
    wait_for(Duration::from_secs(10), "the pane closed", || output_pane().is_none());

    // Closing one that still runs, or opening another's in its place, leaves the job alone.
    live.run("corral", &["jobs", "show", &id_of("one"), "--split"]);
    live.wait_screen(&output_pane().unwrap(), &["one went on", "Enter closes this pane"]);
    live.run("corral", &["jobs", "show", &id_of("two"), "--split"]);
    live.wait_screen(&output_pane().unwrap(), &["two began"]);
    assert_eq!(live.run("herdr", &["pane", "list", "--workspace", &live.workspace]).matches(r#""corral:job""#).count(), 1);
    live.run("herdr", &["pane", "send-keys", &output_pane().unwrap(), "ctrl+c"]);
    wait_for(Duration::from_secs(10), "the pane closed", || output_pane().is_none());
    let listed = live.run("corral", &["jobs"]);
    assert!(listed.contains("running"), "{listed}");

    // What it printed, whole, to who asks for it; not to an agent the rules keep it from.
    assert_eq!(live.run("corral", &["jobs", "show", &id_of("one")]), "one began\n\u{1b}]0;taken\u{7}one went on\n");
    live.config(r#"{"agents":"on","agent_output":"structure","update_check":"off"}"#);
    let (code, out, err) = job(&live, &live.agent, &["-e", "cat('patient', 4711)"]);
    assert!(code == 0 && !out.contains("4711"), "{code} {out} {err}");
    live.run("herdr", &["pane", "report-agent", "--source", "corral-test", "--agent", "claude", "--state", "idle", &live.agent]);
    let last = live.run("corral", &["jobs", "--json"]).split(r#"{"id":"#).last().unwrap().split('"').nth(1).unwrap().to_string();
    for args in [&["jobs", "show"][..], &["jobs", "show", &last, "--split"], &["_job-output", &last]] {
        let agents = live.command("corral").env("HERDR_PANE_ID", &live.agent).args(args).stdin(Stdio::null()).output().unwrap();
        assert!(agents.status.code() == Some(3) && agents.stdout.is_empty() && !String::from_utf8_lossy(&agents.stderr).contains("4711"), "{args:?}: {agents:?}");
    }
    let window_of_yours = live.command("corral").env("HERDR_PANE_ID", &live.agent).arg("_jobs").stdin(Stdio::null()).output().unwrap();
    assert!(String::from_utf8_lossy(&window_of_yours.stderr).contains("an agent runs corral jobs"), "{window_of_yours:?}");
    assert!(output_pane().is_none());

    // Alone in a tab, closing Corral there closes it, and the layout of the other tab stays.
    let tab = live.run("herdr", &["tab", "create", "--workspace", &live.workspace]);
    let (tab, alone) = (field(&tab, "tab_id").unwrap(), field(&tab, "pane_id").unwrap());
    live.run("herdr", &["pane", "rename", &alone, "corral:job"]);
    let layouts = || std::fs::read_to_string(live.dir.join("state/corral/layout.json")).unwrap();
    let before = layouts();
    let closed = live.command("corral").env("HERDR_TAB_ID", &tab).arg("close").stdin(Stdio::null()).output().unwrap();
    assert!(closed.status.success() && String::from_utf8_lossy(&closed.stdout).contains("the job goes on"), "{closed:?}");
    let left = live.run("herdr", &["pane", "list", "--workspace", &live.workspace]);
    assert!(output_pane().is_none() && [&live.agent, &live.console, &live.vars].iter().all(|p| left.contains(&format!("\"{p}\""))), "{left}");
    assert_eq!(before, layouts());

    // Where Corral's panes aren't open, under the pane you are in.
    let created = live.run("herdr", &["workspace", "create", "--cwd", live.dir.join("proj").to_str().unwrap()]);
    let bare = field(&created, "workspace_id").unwrap();
    let split = live.command("corral").env("HERDR_WORKSPACE_ID", &bare).args(["jobs", "show", &id_of("one"), "--split"]).stdin(Stdio::null()).output().unwrap();
    assert!(split.status.success(), "{split:?}");
    let panes = live.run("herdr", &["pane", "list", "--workspace", &bare]);
    assert!(panes.contains(r#""corral:job""#) && panes.matches(r#""pane_id""#).count() == 2, "{panes}");

    // x asks, and Enter stops it.
    live.run("herdr", &["pane", "run", &window, "corral _jobs"]);
    live.wait_screen(&window, &["Tries two", "x stop it"]);
    live.run("herdr", &["pane", "send-keys", &window, "x"]);
    live.wait_screen(&window, &["Enter stop it"]);
    live.run("herdr", &["pane", "send-keys", &window, "enter"]);
    live.wait_screen(&window, &["stopped; the files"]);
    assert_eq!(two.wait().unwrap().code(), Some(130));
}

/// An agent whose request waits hears what for: another request, with its code and for how
/// long, or something the user runs, whose code it isn't told. One that gives up says the
/// same, and that corral run needn't wait.
#[test]
#[ignore]
fn a_request_that_waits_says_what_for() {
    let live = Live::start("busy");
    let first_code = format!("{}; cat('first\\n')", live.hold("first"));
    let (first, second) = std::thread::scope(|s| {
        let first = s.spawn(|| live.eval(&[&first_code]));
        live.wait_held("first");
        let second = s.spawn(|| live.eval(&["cat('second\\n')"]));
        std::thread::sleep(Duration::from_secs(7));
        live.release("first");
        (first.join().unwrap(), second.join().unwrap())
    });
    assert!(first.0 == 0 && !first.1.contains("waiting"), "{}", first.1);
    assert!(second.0 == 0 && second.1.contains("second"), "{}", second.1);
    assert!(second.1.contains("waiting for its turn: the R console has been running another request for") && second.1.contains("first.held"), "{}", second.1);
    assert_eq!(second.1.matches("corral run runs it apart").count(), 1, "said once: {}", second.1);
    // Something of the user's.
    live.run("herdr", &["pane", "run", &live.console, &live.hold("mine")]);
    live.wait_held("mine");
    let (code, text) = live.eval(&["--wait-idle", "1", "cat('third\\n')"]);
    live.release("mine");
    assert!(code == 2 && text.contains("the R console is busy with something the user runs") && text.contains("corral run runs it apart"), "{code} {text}");
    assert!(!text.contains("mine.held") && !text.contains("third\n"), "{text}");
}

/// The user's rules hold for a job as for a request in the console: high-risk code asks,
/// with the script's name; what they allow for the session covers both; a sensitive project
/// always asks and gives back no values; and with agents off nothing runs.
#[test]
#[ignore]
fn a_job_keeps_to_the_users_rules() {
    let live = Live::start_full("jobrules", &[], |proj| {
        std::fs::create_dir_all(proj.join("scripts")).unwrap();
        std::fs::write(proj.join("scripts/load.R"), "n <- nchar(Sys.getenv('DB_PASSWORD'))\ncat('loaded', n, '\\n')\nd <- data.frame(id = 4711:4720, v = 1)\nprint(d)\n").unwrap();
    });
    live.link_plugin();
    live.config(r#"{"agents":"balanced","update_check":"off"}"#);
    let proj = live.dir.join("proj").canonicalize().unwrap();
    let load = |answer: Option<&str>| std::thread::scope(|s| {
        let (tx, rx) = std::sync::mpsc::channel();
        s.spawn(|| { let tx = tx; tx.send(job(&live, &live.agent, &["scripts/load.R"])).unwrap() });
        let request = answer.map(|a| live.answer_popup(&[], a)).unwrap_or_default();
        let got = rx.recv_timeout(Duration::from_secs(30)).unwrap_or_else(|_| {
            live.answer_popup(&[], "refuse");
            panic!("it asked, and shouldn't have")
        });
        (got, request)
    });
    let ((code, out, err), request) = load(Some("refuse"));
    assert!(code == 3 && out.is_empty() && err.contains("refused"), "{code} {out} {err}");
    assert!(request.contains(r#""job":"load.R""#) && request.contains("$DB_PASSWORD (scripts/load.R)") && request.contains("DB_PASSWORD"), "{request}");
    // Yes to the same for the session: the next job doesn't ask, nor does the console.
    let ((code, out, _), _) = load(Some("run-session"));
    assert!(code == 0 && out.starts_with("loaded "), "{code} {out}");
    assert_eq!(load(None).0.0, 0);
    assert_eq!(live.eval(&["source('scripts/load.R')"]).0, 0, "the same script in the console");
    // A copy of the project: its credentials are others, and so is its script of that name. It
    // asks once there, saying where, and the same doesn't ask again.
    let copy = live.dir.canonicalize().unwrap().join("copy");
    std::fs::create_dir_all(copy.join("scripts")).unwrap();
    std::fs::write(copy.join(".here"), "").unwrap();
    std::fs::write(copy.join("scripts/load.R"), "n <- nchar(Sys.getenv('DB_PASSWORD'))\nsystem2('true')\ncat('copy', n, '\\n')\n").unwrap();
    let in_copy = |answer: Option<&str>| std::thread::scope(|s| {
        let (tx, rx) = std::sync::mpsc::channel();
        s.spawn(|| {
            let tx = tx;
            let out = live.command("corral").env("HERDR_ENV", "1").env("HERDR_PANE_ID", &live.agent).current_dir(&copy).args(["run", "scripts/load.R"]).stdin(Stdio::null()).output().unwrap();
            tx.send(String::from_utf8_lossy(&out.stdout).into_owned()).unwrap()
        });
        let request = answer.map(|a| live.answer_popup(&[], a)).unwrap_or_default();
        let got = rx.recv_timeout(Duration::from_secs(30)).unwrap_or_else(|_| {
            live.answer_popup(&[], "refuse");
            panic!("it asked again in the copy")
        });
        (got, request)
    });
    let (out, request) = in_copy(Some("run-session"));
    assert!(out.starts_with("copy ") && request.contains("$DB_PASSWORD [") && request.contains("/copy]") && request.contains(r#""yes_keeps":true"#), "{out} {request}");
    assert!(in_copy(None).0.starts_with("copy "));
    let profile = live.run("corral", &["profile"]);
    assert!(profile.contains("$DB_PASSWORD") && profile.contains("system2 (scripts/load.R) [") && profile.contains("/copy]"), "{profile}");
    // With review, the user sees the output first, and what they keep doesn't reach it.
    live.config(r#"{"agents":"on","agent_output":"review","update_check":"off"}"#);
    // A long one is cut, and what they share is what they saw: not where the rest is.
    for (answer, seen) in [("keep", false), ("share", true)] {
        let (code, out, _) = std::thread::scope(|s| {
            let asking = s.spawn(|| job(&live, &live.agent, &["-e", "cat('n is', 4711, strrep('x', 50000))"]));
            let request = live.answer_popup(&[], answer);
            assert!(request.contains("n is 4711"), "{request}");
            asking.join().unwrap()
        });
        assert!(code == 0 && out.contains("4711") == seen && out.contains("output cut") == seen && !out.contains("out.log"), "{answer}: {out}");
        assert!(audit_lines(&live).last().unwrap().contains(&format!(r#""shared":{seen}"#)), "{answer}");
    }
    live.config(r#"{"agents":"balanced","update_check":"off"}"#);
    // Sensitive: asks even so, and brings back how it went and the shapes, no values.
    live.run("corral", &["profile", "sensitive", "--project", proj.to_str().unwrap()]);
    let ((code, out, err), _) = load(Some("run"));
    assert!(code == 0 && !out.contains("4711") && !out.contains("loaded") && !err.contains("4711"), "{code} {out} {err}");
    assert!(out.contains("restricted output") && out.contains("d (data.frame, 10 × 2)"), "{out}");
    let listed = live.command("corral").env("HERDR_PANE_ID", &live.agent).args(["jobs", "--json"]).stdin(Stdio::null()).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&listed.stdout).matches("out.log").count(), 4, "only a full output's file is named: {listed:?}");
    live.config(r#"{"agents":"off","update_check":"off"}"#);
    let (code, _, err) = job(&live, &live.agent, &["-e", "1"]);
    assert!(code == 3 && err.contains("can't run code"), "{code} {err}");
    let log = audit_lines(&live);
    for (decision, n) in [("refused", 1), ("ran", 8), ("ended", 7), ("blocked", 1)] {
        assert_eq!(log.iter().filter(|l| l.contains(&format!(r#""decision":"{decision}""#))).count(), n, "{decision}: {log:?}");
    }
}

/// A script can be told what to do by an environment variable, and then a rehearsal and the
/// real run are the same command and the same code: the popup, the log and `corral jobs`
/// name those set for it that it reads, or a script it loads does, never a secret's value.
#[test]
#[ignore]
fn a_job_names_the_variables_it_was_given() {
    let live = Live::start_full("jobvars", &[], |proj| {
        std::fs::write(proj.join("options.R"), "limit <- Sys.getenv('MOST_ROWS', '10')\n").unwrap();
        std::fs::write(proj.join("weekly.R"), "source('options.R')\nfirm <- identical(Sys.getenv('REGISTER'), '1')\nn <- nchar(Sys.getenv('DB_PASSWORD'))\ncat(if (firm) 'registered' else 'rehearsal', limit, '\\n')\n").unwrap();
    });
    live.link_plugin();
    live.config(r#"{"agents":"balanced","update_check":"off"}"#);
    let secret = format!("hunter{}", 2);
    let run = |vars: &[(&str, &str)], args: &[&str], answer: Option<&str>| std::thread::scope(|s| {
        let (tx, rx) = std::sync::mpsc::channel();
        s.spawn(|| {
            let tx = tx;
            let out = live.command("corral").env("HERDR_PANE_ID", &live.agent).envs(vars.iter().copied()).arg("run").args(args).stdin(Stdio::null()).output().unwrap();
            tx.send(String::from_utf8_lossy(&out.stdout).into_owned()).unwrap()
        });
        let request = answer.map(|a| live.answer_popup(&[], a)).unwrap_or_default();
        let out = rx.recv_timeout(Duration::from_secs(30)).unwrap_or_else(|_| {
            live.answer_popup(&[], "refuse");
            panic!("it asked, and shouldn't have")
        });
        (out, request)
    });
    let (out, request) = run(&[], &["weekly.R"], Some("run"));
    assert!(out.starts_with("rehearsal 10") && request.contains(r#""code":"corral run weekly.R\n"#), "{out} {request}");
    let given = [("REGISTER", "1"), ("MOST_ROWS", "50"), ("DB_PASSWORD", secret.as_str()), ("NOT_READ", "7")];
    let (out, request) = run(&given, &["weekly.R"], Some("run-session"));
    assert!(out.starts_with("registered 50"), "{out}");
    let command = "REGISTER=1 DB_PASSWORD=… MOST_ROWS=50 corral run weekly.R";
    assert!(request.contains(&format!(r#""code":"{command}\n"#)), "{request}");
    // Allowed for the session, it doesn't ask again with other values: the log has them.
    assert!(run(&[("MOST_ROWS", "7")], &["weekly.R"], None).0.starts_with("rehearsal 7"));
    let (_, request) = run(&[("STEP", "two")], &["-e", "Sys.getenv('STEP'); unlink('gone.txt')"], Some("run"));
    assert!(request.contains(r##""code":"# set for it: STEP=two\nSys.getenv"##), "{request}");
    let log = audit_lines(&live);
    let ran: Vec<&String> = log.iter().filter(|l| l.contains(r#""decision":"ran""#)).collect();
    assert_eq!(ran.len(), 4, "{log:?}");
    for (line, has) in ran.iter().zip([r#""code":"corral run weekly.R""#, &format!(r#""code":"{command}""#), r#""code":"MOST_ROWS=7 corral run weekly.R""#, r#""variables":["STEP=two"]"#]) {
        assert!(line.contains(has), "{has}: {line}");
    }
    let listed = live.command("corral").env("HERDR_PANE_ID", &live.agent).args(["jobs", "--json"]).stdin(Stdio::null()).output().unwrap();
    let listed = String::from_utf8_lossy(&listed.stdout);
    assert!(listed.contains(command), "{listed}");
    for text in [&log.join("\n"), &listed.to_string()] {
        assert!(!text.contains(&secret) && !text.contains("NOT_READ"), "{text}");
    }
}

/// Two consoles that run at once see each other's files: both lines say so, and a request
/// that ran alone doesn't.
#[test]
#[ignore]
fn files_written_while_two_consoles_run_are_doubtful() {
    let live = Live::start("both");
    live.link_plugin();
    assert_eq!(live.eval(&["writeLines('a', 'alone.txt')"]).0, 0);
    assert_eq!(live.eval(&["--lang", "python", "y = 1"]).0, 0);
    std::thread::scope(|s| {
        let slow = s.spawn(|| live.eval(&["--lang", "r", &format!("{}; z <- 1", live.hold("r"))]));
        live.wait_held("r");
        let (code, text) = live.eval(&["--lang", "python", "n = open('py.txt', 'w').write('abc')"]);
        live.release("r");
        assert!(code == 0 && text.contains("py.txt: new") && text.contains("may have written some of these"), "{text}");
        let (code, text) = slow.join().unwrap();
        assert!(code == 0 && text.contains("may have written some of these"), "{text}");
    });
    let log = std::fs::read_to_string(live.dir.join("state/corral/audit.jsonl")).unwrap();
    let l: Vec<&str> = log.lines().collect();
    assert!(l[0].contains("alone.txt") && !l[0].contains("alongside"), "{log}");
    assert!(l[2].contains(r#""alongside":["#) && l[3].contains(r#""alongside":["#), "{log}");
}

/// Ctrl+C in the console stops what an agent started, and the session's
/// objects stay.
#[test]
#[ignore]
fn ctrl_c_interrupts_and_keeps_the_session() {
    let live = Live::start("interrupt");
    assert_eq!(live.eval(&["y <- 7"]).0, 0);
    let (code, text) = live.eval(&["--timeout", "1", "Sys.sleep(60)"]);
    assert_eq!(code, 2, "{text}");
    let pressed = Instant::now();
    live.run("herdr", &["pane", "send-keys", &live.console, "ctrl+c"]);
    let (code, text) = live.eval(&["--wait-idle", "10", r#"cat("y =", y, "\n")"#]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("y = 7"), "{text}");
    assert!(pressed.elapsed() < Duration::from_secs(10), "it took {:?}", pressed.elapsed());
}

/// When R dies in the middle of a request, the agent hears it at once instead of
/// waiting out its timeout, and the next request gets a new session.
#[test]
#[ignore]
fn a_crash_is_reported_at_once() {
    let live = Live::start("crash");
    let pid = live.kernel_pid();
    let started = Instant::now();
    let (code, text) = std::thread::scope(|s| {
        let request = s.spawn(|| live.eval(&["--timeout", "60", r#"cat("started\n"); Sys.sleep(30)"#]));
        std::thread::sleep(Duration::from_millis(1500));
        Command::new("kill").args(["-9", &pid.to_string()]).status().unwrap();
        request.join().unwrap()
    });
    assert_eq!(code, 1, "{text}");
    assert!(text.contains("console ended"), "{text}");
    assert!(started.elapsed() < Duration::from_secs(10), "the agent waited {:?}", started.elapsed());
    let audit = std::fs::read_to_string(live.dir.join("state/corral/audit.jsonl")).unwrap();
    assert!(audit.lines().last().unwrap().contains(r#""status":"console ended""#), "{audit}");

    let (code, text) = live.eval(&[r#"cat("fresh\n")"#]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("fresh"), "{text}");
    assert_ne!(live.kernel_pid(), pid);
}

/// Reading the variables while an agent keeps changing them never finds a
/// half-written file: R writes vars.json whole, then moves it into place.
#[test]
#[ignore]
fn variables_are_never_read_half_written() {
    let live = Live::start("vars");
    let stop = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|s| {
        let writer = s.spawn(|| {
            for i in 0..15 {
                let code = format!("v{i} <- data.frame(a = seq_len({}), b = letters[1 + {i} %% 26])", 1000 * (i + 1));
                let (status, text) = live.eval(&[&code]);
                assert_eq!(status, 0, "{text}");
            }
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
        });
        let mut reads = 0;
        while !stop.load(std::sync::atomic::Ordering::Relaxed) {
            let out = live.corral(&["vars", "--json"]);
            let text = String::from_utf8_lossy(&out.stdout);
            assert!(out.status.success(), "corral vars: {}", String::from_utf8_lossy(&out.stderr));
            assert!(text.trim_start().starts_with('{') && text.trim_end().ends_with('}'), "read {reads}: {text}");
            reads += 1;
        }
        writer.join().unwrap();
        assert!(reads > 5, "only {reads} reads");
    });
    // The last request returns before the console describes its objects.
    wait_for(Duration::from_secs(5), "v14 in the variables", || {
        String::from_utf8_lossy(&live.corral(&["vars", "--json"]).stdout).contains("v14")
    });
}

/// When R crashes, the console starts a new session by itself and says so:
/// the pane doesn't fall back to the shell, and the next request runs at once.
#[test]
#[ignore]
fn r_comes_back_by_itself_after_a_crash() {
    let live = Live::start("restart");
    std::thread::sleep(Duration::from_secs(6)); // a kernel that crashes on starting isn't started again
    let old = live.kernel_pid();
    Command::new("kill").args(["-9", &old.to_string()]).status().unwrap();
    let end = Instant::now() + Duration::from_secs(30);
    while !live.session("r").is_some_and(|(p, _)| p != old) {
        assert!(Instant::now() < end, "no new R session after 30 s; the console shows:\n{}", live.screen(&live.console));
        std::thread::sleep(Duration::from_millis(200));
    }
    live.wait_screen(&live.console, &["R ended unexpectedly"]);
    let started = Instant::now();
    let (code, text) = live.eval(&[r#"cat("back\n")"#]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("back"), "{text}");
    assert!(started.elapsed() < Duration::from_secs(5), "it took {:?}", started.elapsed());
}

/// When R starts its plot watcher again during `corral eval` (it had died), the eval
/// doesn't wait: the watcher keeps none of R's descriptors, httpgd's socket among them.
#[test]
#[ignore]
fn an_eval_that_starts_the_watcher_again_doesnt_wait() {
    let live = Live::start_with("rwatch2", &[("CORRAL_BROWSER", "print")]);
    assert_eq!(live.eval(&["plot(1:3)"]).0, 0);
    let sid = live.session_id("r");
    let pid_file = live.dir.join(format!("state/corral/sessions/{sid}/keep-plots.pid"));
    let read_pid = || std::fs::read_to_string(&pid_file).ok().and_then(|p| p.trim().parse::<i64>().ok());
    wait_for(Duration::from_secs(10), "the watcher", || read_pid().is_some_and(alive));
    let first = read_pid().unwrap();
    crash(first);
    let start = Instant::now();
    let (code, text) = live.eval(&["plot(3:1)"]);
    let took = start.elapsed();
    assert!(code == 0 && text.contains("saved to"), "{text}");
    assert!(took < Duration::from_secs(5), "the eval took {took:?}");
    wait_for(Duration::from_secs(10), "a new watcher", || read_pid().is_some_and(|p| p != first && alive(p)));
    // Its own requests to httpgd open sockets too; one that R also has, it got from R.
    let sockets = |pid: i64| std::fs::read_dir(format!("/proc/{pid}/fd")).map(|d| d.flatten()
        .filter_map(|e| std::fs::read_link(e.path()).ok()).map(|l| l.to_string_lossy().to_string())
        .filter(|l| l.starts_with("socket:")).collect::<Vec<_>>()).unwrap_or_default();
    let r = sockets(live.kernel_pid());
    let shared: Vec<String> = sockets(read_pid().unwrap()).into_iter().filter(|s| r.contains(s)).collect();
    assert!(shared.is_empty(), "the watcher holds R's sockets: {shared:?}");
}

/// A newer Corral, once the daily check has found one, shows at the foot of the
/// variables pane and names itself in the palette, and goes once it is installed:
/// herdr's toast, the other way Corral tells, is off by default.
#[test]
#[ignore]
fn a_newer_version_shows_in_the_variables_pane() {
    let live = Live::start("newer");
    // As the daily check leaves it; checks on (the harness turns them off), but the layout
    // is already open, so nothing asks GitHub.
    live.config(r#"{"agents":"on","update_check":"on"}"#);
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    std::fs::write(live.dir.join("state/corral/update-check.json"), format!(r#"{{"checked":{now},"latest":"9.9.9"}}"#)).unwrap();
    live.wait_screen(&live.vars, &["Corral 9.9.9 is out: ctrl+b space → Update"]);
    let palette = live.run("corral", &["keys", "--json"]);
    assert!(palette.contains("Update: Corral 9.9.9 is out, install it"), "{palette}");
    // Installed (the install record says 9.9.9): the pane, still the old binary, drops it.
    std::fs::write(live.dir.join("state/corral/install.json"), r#"{"version":"9.9.9"}"#).unwrap();
    wait_for(Duration::from_secs(20), "the notice to go", || !live.screen(&live.vars).contains("9.9.9"));
    assert!(!live.run("corral", &["keys", "--json"]).contains("9.9.9"));
}

/// The daily check, with GitHub stood in for: a newer version is told once, to herdr and on
/// the desktop (notify-send here), with how to get it and what it brings, from the start of
/// its release notes. The next check tells nothing again.
#[test]
#[ignore]
fn a_newer_version_is_told_once_with_what_it_brings() {
    let live = Live::start("notice");
    let bin = live.dir.join("bin");
    std::fs::write(bin.join("curl"), concat!(
        "#!/bin/sh\n",
        "case \"$*\" in\n",
        "  *releases/latest*) printf 'https://github.com/paulovillarroel/corral-term/releases/tag/v9.9.9' ;;\n",
        "  *raw.githubusercontent.com/paulovillarroel/corral-term/v9.9.9/CHANGELOG.md*)\n",
        "    printf '# Changelog\\n\\n## 9.9.9\\n\\nPlots in `color`; and a **faster** console.\\n\\n- **Plots.** In color.\\n' ;;\n",
        "  *) exit 22 ;;\n",
        "esac\n")).unwrap();
    let told = live.dir.join("told");
    let notifier = |script: &str| {
        std::fs::write(bin.join("notify-send"), script).unwrap();
        std::fs::set_permissions(bin.join("notify-send"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    };
    std::fs::set_permissions(bin.join("curl"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let check = |herdr: bool| {
        let mut c = live.command("corral");
        c.env("DISPLAY", ":99").env_remove("WAYLAND_DISPLAY").arg("_update-check");
        if !herdr {
            c.env("HERDR_SOCKET_PATH", live.dir.join("no-herdr.sock"));
        }
        // macOS's notifications have no stand-in: none on the machine running the tests.
        if cfg!(target_os = "macos") {
            c.env("CORRAL_BROWSER", "print");
        }
        c.output().unwrap()
    };
    let state = || std::fs::read_to_string(live.dir.join("state/corral/update-check.json")).unwrap().split_whitespace().collect::<String>();

    // Nothing reached you (no herdr, a notifier that failed): told another day.
    notifier("#!/bin/sh\nexit 1\n");
    assert!(check(false).status.success());
    assert!(state().contains(r#""latest":"9.9.9""#) && !state().contains("told"), "{}", state());

    // The desktop's notice alone counts (herdr's too, on macOS, whose notices aren't shown here).
    notifier(&format!("#!/bin/sh\nprintf '%s\\n' \"$@\" >> {}\n", told.display()));
    let out = check(cfg!(target_os = "macos"));
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(state().contains(r#""told":"9.9.9""#) && state().contains(r#""latest":"9.9.9""#), "{}", state());
    if cfg!(target_os = "linux") {
        let notice = || std::fs::read_to_string(&told).unwrap_or_default();
        wait_for(Duration::from_secs(10), "the desktop's notice", || {
            notice().contains("Corral 9.9.9 is out · ctrl+b space → Update") && notice().contains("Plots in color; and a faster console.")
        });
        std::fs::remove_file(&told).unwrap();
    }
    // Told once: the next check finds the same version and says nothing.
    assert!(check(true).status.success());
    std::thread::sleep(Duration::from_secs(1));
    assert!(!told.exists(), "told twice: {}", std::fs::read_to_string(&told).unwrap_or_default());
}

/// A newer Corral the daily check found is offered when the workspace opens, in a popup
/// with what it brings, and then not for a week. quiet keeps the notice at the foot of the
/// variables pane and never opens the popup. Nothing asks GitHub: the check is recent.
#[test]
#[ignore]
fn a_newer_version_is_offered_once_a_week() {
    let live = Live::start("offer");
    live.link_plugin();
    let version = env!("CARGO_PKG_VERSION");
    let state = live.dir.join("state/corral");
    let offered = state.join("update-offer.json");
    let offered_now = || std::fs::read_to_string(&offered).unwrap_or_default();
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    std::fs::write(state.join("update-check.json"), format!(
        r#"{{"checked":{now},"latest":"9.9.9","summary":{{"version":"9.9.9","text":"Plots in color, and a console that starts faster."}}}}"#)).unwrap();
    // A published package: a copy of the repository is updated with git, and never offered.
    std::fs::write(state.join("install.json"), format!(r#"{{"version":"{version}","in_place":false}}"#)).unwrap();
    let open = || {
        let out = live.corral(&["layout", "--editor", ""]);
        assert!(out.status.success(), "corral layout: {}", String::from_utf8_lossy(&out.stderr));
    };

    // quiet: the foot of the variables pane says so, and no popup opens.
    live.config(r#"{"agents":"on","update_check":"quiet"}"#);
    open();
    live.wait_screen(&live.vars, &["Corral 9.9.9 is out: ctrl+b space → Update"]);
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(live.running("_update-offer-due") + live.running("_update-offer"), 0, "quiet opened the offer");
    assert!(!offered.exists(), "{}", offered_now());

    // The popup's program in a pane of its own, so its screen can be read.
    live.config(r#"{"agents":"on","update_check":"on"}"#);
    let split = live.run("herdr", &["pane", "split", &live.console, "--direction", "down"]);
    let pane = field(&split, "pane_id").unwrap_or_else(|| panic!("no pane in {split}"));
    live.run("herdr", &["pane", "run", &pane, "corral _update-offer"]);
    live.wait_screen(&pane, &["Corral 9.9.9 is out", &format!("you have {version}"),
                              "Plots in color, and a console that starts faster.",
                              "Enter install it now", "Esc later: offered again in a week",
                              "Without this popup: corral config update_check quiet"]);
    assert!(offered_now().contains("9.9.9"), "the popup didn't note the offer: {}", offered_now());
    std::thread::sleep(Duration::from_millis(1200));
    live.run("herdr", &["pane", "send-keys", &pane, "esc"]);
    wait_for(Duration::from_secs(10), "the popup to close on Esc", || !live.screen(&pane).contains("Esc later"));

    // Enter hands over to corral update, in the same popup: here GitHub can't be reached
    // (a curl that fails), so it says so and waits for Enter.
    let curl = live.dir.join("bin/curl");
    std::fs::write(&curl, "#!/bin/sh\nexit 22\n").unwrap();
    std::fs::set_permissions(&curl, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    // Keys typed for another pane don't answer it: the Enter that ran the command, still on
    // its way as the popup opens, and an Enter right after another key, mid-sentence.
    live.run("herdr", &["pane", "run", &pane, "corral _update-offer"]);
    live.wait_screen(&pane, &["Enter install it now"]);
    std::thread::sleep(Duration::from_millis(1500));
    live.run("herdr", &["pane", "send-keys", &pane, "x", "enter"]);
    std::thread::sleep(Duration::from_millis(1500));
    assert!(live.screen(&pane).contains("Enter  install it now"), "a stray key answered: {}", live.screen(&pane));
    live.run("herdr", &["pane", "send-keys", &pane, "enter"]);
    live.wait_screen(&pane, &["couldn't find out the latest version", "Press Enter to close."]);
    live.run("herdr", &["pane", "send-keys", &pane, "enter"]);
    std::fs::remove_file(&curl).unwrap();

    // Offered a moment ago: opening the workspace doesn't offer it again.
    open();
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(live.running("_update-offer-due") + live.running("_update-offer"), 0, "offered twice in a week");

    // A week later (no record of the offer, here): it opens by itself, once the layout is ready.
    std::fs::remove_file(&offered).unwrap();
    open();
    wait_for(Duration::from_secs(20), "the offer's popup", || live.running("_update-offer") > 0);
    wait_for(Duration::from_secs(10), "the offer noted", || offered_now().contains("9.9.9"));
}

/// A month without a look for a newer Corral (the sensitive profile has no daily check):
/// the variables pane says so, and a look made since puts it away. Nothing asks GitHub.
#[test]
#[ignore]
fn a_month_without_a_look_shows_in_the_variables_pane() {
    let live = Live::start("remind");
    live.config(r#"{"agents":"on","update_check":"off"}"#);
    let state = live.dir.join("state/corral/update-check.json");
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    let version = env!("CARGO_PKG_VERSION");
    std::fs::write(&state, format!(r#"{{"checked":{now},"looked":{},"latest":"{version}"}}"#, now - 40 * 86_400)).unwrap();
    live.wait_screen(&live.vars, &["No update check in 40 days: ctrl+b space → Update"]);
    let palette = live.run("corral", &["keys", "--json"]);
    assert!(palette.contains("Update: look for a newer version (40 days since the last look)"), "{palette}");
    // A look since that reached GitHub (the daily check, or `corral update --check`): the row
    // is the hints again. An attempt that didn't (`checked` alone, as above) didn't put it away.
    std::fs::write(&state, format!(r#"{{"checked":{now},"looked":{now},"latest":"{version}"}}"#)).unwrap();
    wait_for(Duration::from_secs(20), "the reminder to go", || !live.screen(&live.vars).contains("No update check"));
}

/// A single value that may be a secret shows no preview, in R and in Python, so an agent
/// reading `corral vars --json` (full output here) doesn't get it, and it isn't written to
/// the session's vars.json either: named like one, or shaped like one. Other values show.
#[test]
#[ignore]
fn values_that_may_be_secrets_show_no_preview() {
    let live = Live::start("secrets");
    // The made-up secrets are put together in the session, so no string here looks like one.
    let code = r#"db_password <- paste0("hunter", "2-xyz"); conn_url <- paste0("postgres://ana", ":", "s3cr3t-pw", "@db.example.org/clinic"); my_key <- paste0("sk", "-abc123def456"); cache_url <- paste0("redis://", ":", "pw2-zz", "@localhost:6379"); n_rows <- 42L; author <- "Paulo"; subsecretaria <- "Redes""#;
    assert_eq!(live.eval(&[code]).0, 0);
    let python = "db_password = 'hunter' + '2-xyz'; conn_url = 'postgres://ana' + ':' + 's3cr3t-pw' + '@db.example.org/clinic'; my_key = 'sk' + '-abc123def456'; cache_url = 'redis://' + ':' + 'pw2-zz' + '@localhost:6379'; n_rows = 42; author = 'Paulo'; subsecretaria = 'Redes'";
    assert_eq!(live.eval(&["--lang", "python", "--timeout", "180", python]).0, 0);
    for lang in ["r", "python"] {
        let vars = || String::from_utf8_lossy(&live.corral(&["vars", "--json", "--lang", lang]).stdout).to_string();
        wait_for(Duration::from_secs(20), "the variables", || vars().contains("n_rows"));
        let json = vars();
        assert!(json.contains(r#""restricted": false"#), "{lang}: {json}");
        for secret in ["hunter2", "s3cr3t-pw", "sk-abc123", "pw2-zz"] {
            assert!(!json.contains(secret), "{lang}: {secret} reached the agent: {json}");
        }
        assert_eq!(json.matches("hidden: may be a secret").count(), 4, "{lang}: {json}");
        // "Subsecretaria" has a "secret" in it, and is a ministry.
        assert!(json.contains("42") && json.contains("Paulo") && json.contains("Redes"), "{lang}: other values show: {json}");
        let file = std::fs::read_to_string(live.session_dir(lang).unwrap().join("vars.json")).unwrap();
        assert!(!file.contains("hunter2") && !file.contains("s3cr3t-pw"), "{lang}: on disk: {file}");
    }
}

/// `corral context` tells an agent, in one call and without starting anything, which
/// consoles run, whether SQL works in each, and the rules as they apply to each session.
#[test]
#[ignore]
fn context_tells_an_agent_where_it_is_and_its_rules() {
    let live = Live::start("context");
    let context = || {
        let json = live.run("corral", &["context", "--json"]);
        let at = json.find(r#""python":"#).expect("no python in the context");
        let (r, python) = json.split_at(at);
        (json.clone(), r.to_string(), python.to_string())
    };
    let (all, r, python) = context();
    // R runs, in view, with its session; SQL as R itself sees it.
    let (_, sql) = live.eval(&[r#"cat("sql:", all(nzchar(c(system.file(package = "duckdb"), system.file(package = "DBI")))), "\n")"#]);
    let sql = if sql.contains("sql: TRUE") { "true" } else { "false" };
    for part in [r#""r":{"running":true"#, r#""showing":true"#, &format!(r#""sql":{sql}"#), r#""sensitive":false,"access":"on","output":"full","profile":"open""#] {
        assert!(r.contains(part), "{part} missing in {all}");
    }
    assert_eq!(field(&r, "session"), live.session_id("r").into(), "{all}");
    // Python isn't running, says it starts on request, and asking didn't start it.
    assert!(python.contains(r#""running":false,"starts_on_request":true"#), "{all}");
    assert!(live.session("python").is_none(), "corral context started Python");
    assert!(all.contains(r#""agents":{"access":"on","output":"full","profile":"open","panes":[]}"#), "{all}");
    // A session marked sensitive: that console asks and gives only structure; new ones don't.
    assert_eq!(live.eval(&["corral_sensitive()"]).0, 0);
    let (all, r, _) = context();
    assert!(r.contains(r#""sensitive":true,"access":"ask","output":"structure","profile":"sensitive""#), "{all}");
    assert!(all.contains(r#""agents":{"access":"on","output":"full","profile":"open","panes":[]}"#), "{all}");
    // Agents off: it says so, the way eval would refuse.
    live.config(r#"{"agents":"off","update_check":"off"}"#);
    let (all, r, _) = context();
    assert!(r.contains(r#""access":"off""#) && all.contains(r#""agents":{"access":"off""#), "{all}");
    // In words, for the palette's popup.
    let words = live.run("corral", &["context"]);
    assert!(words.contains("R 4.") && words.contains("Python") && words.contains("can't run code"), "{words}");
    // From the palette (Agents: what your agent sees): the action opens that popup.
    live.link_plugin();
    let running = || std::fs::read_dir("/proc").unwrap().flatten()
        .filter_map(|p| std::fs::read(p.path().join("cmdline")).ok())
        .any(|c| String::from_utf8_lossy(&c).replace('\0', " ").ends_with("corral _context "));
    live.run("herdr", &["plugin", "action", "invoke", "context", "--plugin", "corral"]);
    wait_for(Duration::from_secs(20), "the context popup", running);
}

/// How the agent in its pane runs its own shell commands is said where you and it look:
/// in `corral context` (for the agent, and in words for you) and in its pane's border,
/// which drops the words again once it no longer runs. The agent here is a stand-in, a
/// shell named claude as `ps` shows one, with its settings in an empty folder of the
/// test's: first with nothing set, so Claude Code's default, auto mode; then with the flag
/// that turns its checks off. Then Codex, out of any project, in its default sandbox; and
/// Gemini CLI, which asks by default, so its border says nothing of it.
#[test]
#[ignore]
fn how_an_agent_runs_its_shell_is_named() {
    let live = Live::start("skipping");
    live.wait_title("profile: open · R ");
    let settings = live.dir.join("claude-settings");
    std::fs::create_dir_all(&settings).unwrap();
    let stand_in = |flag: &str| format!("CLAUDE_CONFIG_DIR={} bash -c \"exec -a claude sh -c 'sleep 600; :' x {flag}\"", settings.display());
    let in_context = |entry: &str, what: &str| {
        let mut json = String::new();
        wait_for(Duration::from_secs(15), what, || {
            json = live.run("corral", &["context", "--json"]);
            json.contains(entry)
        });
    };

    live.run("herdr", &["pane", "run", &live.agent, &stand_in("")]);
    in_context(&format!(r#""panes":[{{"pane":"{}","agent":"claude","shell":"reviews","mode":"auto","from":"default"}}]"#, live.agent),
               "the agent's default in corral context");
    let words = live.run("corral", &["context"]);
    assert!(words.contains(&format!("Claude Code in {} runs its shell commands without asking you", live.agent)), "{words}");
    assert!(words.contains("these rules cover what an agent sends with corral eval"), "{words}");
    live.wait_title("claude · auto mode · profile: open · R ");
    // With the sensitive profile, auto mode gets a ! and what makes it ask, in corral
    // context and when the profile is chosen: its commands could read the data around
    // corral eval. Here only; under open, above, it has no mark.
    let marked = format!("!        Claude Code in {} runs its shell commands without asking you", live.agent);
    assert!(!words.contains(&marked), "{words}");
    let chosen = live.command("corral").args(["profile", "sensitive"]).output().unwrap();
    let said = String::from_utf8_lossy(&chosen.stderr);
    assert!(chosen.status.success() && said.contains(&format!("Claude Code ({}) runs its shell commands without asking you", live.agent))
            && said.contains(r#""defaultMode": "default""#), "{said}");
    let words = live.run("corral", &["context"]);
    assert!(words.contains(&marked) && words.contains("in a sensitive project, any of them can read the data"), "{words}");
    live.config(r#"{"agents":"on","update_check":"off"}"#);
    live.run("herdr", &["pane", "send-keys", &live.agent, "ctrl+c"]);
    in_context(r#""panes":[]"#, "no agent in corral context");

    let flag = "--dangerously-skip-permissions";
    live.run("herdr", &["pane", "run", &live.agent, &stand_in(flag)]);
    in_context(&format!(r#""panes":[{{"pane":"{}","agent":"claude","shell":"skips","mode":"bypassPermissions","from":"{flag}"}}]"#, live.agent),
               "the agent without its checks in corral context");
    let words = live.run("corral", &["context"]);
    assert!(words.contains(&format!("Claude Code in {} doesn't ask permission ({flag})", live.agent)), "{words}");
    live.wait_title("claude · doesn't ask permission · profile: open · R ");
    // Stopped: the border says it no more, within the 10 s it is looked up again.
    live.run("herdr", &["pane", "send-keys", &live.agent, "ctrl+c"]);
    let mut title = String::new();
    wait_for(Duration::from_secs(15), "the border without the warning", || {
        title = live.agent_title();
        title.starts_with("profile: open · R ")
    });
    assert!(live.run("corral", &["context", "--json"]).contains(r#""panes":[]"#));

    let (codex_home, outside) = (live.dir.join("codex-home"), live.dir.join("no-project"));
    std::fs::create_dir_all(&codex_home).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    live.run("herdr", &["pane", "run", &live.agent,
                        &format!("CODEX_HOME={} bash -c \"exec -a codex sh -c 'sleep 600; :' x -C {}\"", codex_home.display(), outside.display())]);
    in_context(&format!(r#""panes":[{{"pane":"{}","agent":"codex","shell":"reviews","mode":"workspace-write","from":"default"}}]"#, live.agent),
               "Codex's default sandbox in corral context");
    let words = live.run("corral", &["context"]);
    assert!(words.contains(&format!("Codex in {} runs its shell commands without asking you; they run inside a sandbox of its own", live.agent)), "{words}");
    live.wait_title("codex · workspace-write mode · profile: open · R ");
    live.run("herdr", &["pane", "send-keys", &live.agent, "ctrl+c"]);
    in_context(r#""panes":[]"#, "no agent in corral context");

    let gemini_home = live.dir.join("gemini-home");
    std::fs::create_dir_all(&gemini_home).unwrap();
    live.run("herdr", &["pane", "run", &live.agent,
                        &format!("GEMINI_CLI_HOME={} bash -c \"exec -a gemini sh -c 'sleep 600; :'\"", gemini_home.display())]);
    in_context(&format!(r#""panes":[{{"pane":"{}","agent":"gemini","shell":"asks","mode":"default","from":"default"}}]"#, live.agent),
               "Gemini CLI's default in corral context");
    // It asks: within the 10 s the border is looked up again, it names no mode.
    wait_for(Duration::from_secs(15), "the border without Codex's mode", || {
        let title = live.agent_title();
        !title.contains("mode") && title.contains("profile: open · R ")
    });
    live.run("herdr", &["pane", "send-keys", &live.agent, "ctrl+c"]);
    in_context(r#""panes":[]"#, "no agent in corral context");
}

/// An action run from the palette (or a ctrl+b key) that can't do what you asked says why
/// where you see it. herdr keeps what an action prints in its log, and its
/// toasts are off unless you turn them on (this test's herdr has the default), so Corral
/// opens a popup with the reason, named as the palette names the action: here Quarto's
/// render with no document in the editor (an error, which only reached stderr) and the
/// plots with none drawn (a notice, which only reached herdr's toast). One popup each.
#[test]
#[ignore]
fn an_action_that_fails_says_why_in_a_popup() {
    // The plots go to Mirador, not to the viewer of a terminal that draws images.
    let live = Live::start_with("problem", &[("CORRAL_IMAGES", "symbols")]);
    live.link_plugin();
    // Quarto installed or not (CI has none), the render gets as far as the editor's document.
    let quarto = live.dir.join("bin/quarto");
    std::fs::write(&quarto, "#!/bin/sh\nexit 1\n").unwrap();
    std::fs::set_permissions(&quarto, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let invoke = |action: &str| live.run("herdr", &["plugin", "action", "invoke", action, "--plugin", "corral"]);
    // The popup that opens next, once it has been up a second: it waits for Enter or Esc.
    let next = |what: &str| {
        let mut shown = Vec::new();
        wait_for(Duration::from_secs(30), what, || {
            shown = live.problems();
            !shown.is_empty()
        });
        std::thread::sleep(Duration::from_secs(1));
        let still = live.problems();
        assert_eq!(still, shown, "the popup should stay until Enter or Esc, and be the only one");
        let (pid, title, text) = shown.remove(0);
        let _ = Command::new("kill").arg(pid.to_string()).status();
        wait_for(Duration::from_secs(10), "the popup to close", || live.problems().is_empty());
        (title, text)
    };

    invoke("quarto-render");
    let (title, text) = next("the popup of Quarto's render");
    assert_eq!(title, "Quarto: render the document in the editor (the finished file, in its formats)");
    assert!(text.starts_with("no document to render: open it in the script editor"), "{text}");
    // herdr's log keeps it too: the action failed, and why.
    let log = live.run("herdr", &["plugin", "log", "list", "--plugin", "corral"]);
    assert!(log.contains(r#""action_id":"quarto-render""#) && log.contains(r#""status":"failed""#) && log.contains("no document to render"), "{log}");

    invoke("plots");
    let (title, text) = next("the popup of the plots");
    assert_eq!((title.as_str(), text.as_str()), ("No plots", "No plots in this R session yet"));

    // The HTML of the editor's document, with no editor open.
    invoke("open-html");
    let (title, text) = next("the popup of the HTML in the browser");
    assert_eq!(title, "HTML: open the file in the editor in the browser (for a .qmd or .Rmd, its rendered HTML)");
    assert!(text.starts_with("no HTML to open: open it in the script editor"), "{text}");
}

/// A crash while a command runs: the console says why, in words, and which command it
/// was (an agent's request, read from its file), then what came back.
#[test]
#[ignore]
fn a_crash_says_why_and_what_was_running() {
    let live = Live::start("why");
    assert_eq!(live.eval(&["kept <- 1:3"]).0, 0);
    live.wait_checkpoint("r", &["kept"]);
    std::thread::sleep(Duration::from_secs(5)); // older than 5 s: the console starts R again by itself
    let mut request = live.command("corral").args(["eval", "Sys.sleep(60); cat('never\\n')"]).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
    live.wait_screen(&live.console, &["Sys.sleep(60)"]);
    let old = live.kernel_pid();
    crash(old);
    live.wait_screen(&live.console, &["R ended unexpectedly: it was stopped from outside (signal 9), while running: Sys.sleep(60); cat('never\\n')",
                                      "Back in", "with 1 object (kept)"]);
    let _ = request.wait();
}

/// Security profiles: a project marked sensitive makes every session in it ask and give
/// only structure, whatever the global profile; its sessions keep the mark; the pane
/// shows it; and loosening it from a shell without a terminal (an agent) is refused.
#[test]
#[ignore]
fn a_sensitive_project_applies_to_its_sessions() {
    let live = Live::start("profiles");
    let proj = live.dir.join("proj").canonicalize().unwrap();
    let proj = proj.to_str().unwrap();
    // The harness runs agents on: the global profile is open, and code runs at once.
    assert!(live.run("corral", &["profile", "--json"]).contains(r#""global":"open""#));
    assert_eq!(live.eval(&["v <- \"patient-4711\""]).0, 0);
    let vars = || String::from_utf8_lossy(&live.corral(&["vars", "--json"]).stdout).to_string();
    // Before: the value's preview reaches the agent.
    wait_for(Duration::from_secs(10), "v's preview", || vars().contains("patient-4711"));
    live.wait_title("profile: open");
    // Tightening never asks.
    live.run("corral", &["profile", "sensitive", "--project", proj]);
    let shown = live.run("corral", &["profile", "--json", "--project", proj]);
    assert!(shown.contains(r#""profile":"sensitive""#) && shown.contains(r#""global":"open""#), "{shown}");
    // Now each request needs the user's approval: nobody is here to give it, so nothing runs.
    let (code, text) = live.eval(&["cat(40 + 2, '\\n')"]);
    assert_eq!(code, 3, "it ran without approval: {text}");
    assert!(!text.contains("42"), "{text}");
    let ctx = live.run("corral", &["context", "--json"]);
    assert!(ctx.contains(r#""sensitive":true,"access":"ask","output":"structure","profile":"sensitive""#), "{ctx}");
    let sid = live.session_id("r");
    assert!(live.dir.join(format!("state/corral/sessions/{sid}/sensitive")).exists(), "the session wasn't marked");
    // The values' previews go, as in any sensitive session.
    let listed = vars();
    assert!(listed.contains("\"v\"") && !listed.contains("patient-4711"), "{listed}");
    // The agent pane's border says so.
    live.wait_title("profile: sensitive");
    // Loosening it from a shell without a terminal, as an agent's, needs the user: refused.
    let out = live.corral(&["profile", "--project", "--clear", proj]);
    assert!(!out.status.success(), "an agent removed the project's profile: {}", String::from_utf8_lossy(&out.stdout));
    assert!(live.run("corral", &["profile", "--json", "--project", proj]).contains(r#""profile":"sensitive""#));
}

/// A request that moves the session into a sensitive project gets that project's
/// rules for its own result, not only from the next request on; the next request, sent
/// at once, already asks. Through a symlink, and past its timeout, too.
#[test]
#[ignore]
fn moving_into_a_sensitive_project_applies_at_once() {
    let live = Live::start("cdinto");
    let proj = live.dir.join("proj").canonicalize().unwrap();
    for d in ["clinic", "registry"] {
        std::fs::create_dir_all(proj.join(d)).unwrap();
        std::fs::write(proj.join(d).join("datos.txt"), "paciente-4711\n").unwrap();
    }
    std::os::unix::fs::symlink(proj.join("registry"), proj.join("link")).unwrap();
    live.run("corral", &["profile", "sensitive", "--project", proj.join("clinic").to_str().unwrap()]);
    // Registered through the symlink: kept as the real folder.
    live.run("corral", &["profile", "sensitive", "--project", proj.join("link").to_str().unwrap()]);
    // R, in one request: into the project, read. The global profile is open, so it runs,
    // but what comes back is what a sensitive project allows.
    let (code, text) = live.eval(&[r#"setwd("clinic"); cat(readLines("datos.txt"), "\n")"#]);
    assert_eq!(code, 0, "{text}");
    assert!(!text.contains("paciente-4711") && text.contains("profile is sensitive"), "{text}");
    // The next request, at once: it asks, and nobody is here to approve it.
    let (code, text) = live.eval(&[r#"cat(readLines("datos.txt"), "\n")"#]);
    assert_eq!(code, 3, "the next request ran without approval: {text}");
    // Python, through the symlink, past its timeout: the partial output stays out too.
    assert_eq!(live.eval(&["--lang", "python", "--timeout", "180", "print('ready')"]).0, 0);
    let (code, text) = live.eval(&["--lang", "python", "--timeout", "3",
        "import os, time\nos.chdir('link')\nprint(open('datos.txt').read(), flush=True)\ntime.sleep(8)"]);
    assert_eq!(code, 2, "{text}");
    assert!(!text.contains("paciente-4711") && text.contains("profile is sensitive"), "{text}");
}

/// Python: the first request starts the console; objects stay between
/// requests, and two agents asking at once take turns.
#[test]
#[ignore]
fn python_keeps_its_objects_and_takes_turns() {
    let live = Live::start("python");
    let (code, text) = live.eval(&["--lang", "python", "x = 41"]);
    assert_eq!(code, 0, "{text}");
    let (code, text) = live.eval(&["--lang", "python", "print(x + 1)"]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("42"), "{text}");
    let started = Instant::now();
    let (a, b) = std::thread::scope(|s| {
        let a = s.spawn(|| live.eval(&["--lang", "python", "import time; print('A1'); time.sleep(1.5); print('A2')"]));
        std::thread::sleep(Duration::from_millis(100));
        let b = s.spawn(|| live.eval(&["--lang", "python", "import time; print('B1'); time.sleep(1.5); print('B2')"]));
        (a.join().unwrap(), b.join().unwrap())
    });
    assert_eq!((a.0, b.0), (0, 0), "{} / {}", a.1, b.1);
    assert!(a.1.contains("A1\nA2") && !a.1.contains("B1"), "A got: {}", a.1);
    assert!(b.1.contains("B1\nB2") && !b.1.contains("A1"), "B got: {}", b.1);
    assert!(started.elapsed() >= Duration::from_millis(2900), "they ran at once: {:?}", started.elapsed());
}

/// Without --lang, `corral vars --json` lists the console in view, like the variables
/// pane: Python's objects while Python shows, R's again once R does.
#[test]
#[ignore]
fn corral_loads_in_a_project_with_renv() {
    // A project with renv: R reads its .Rprofile, not the user's, and its library
    // hides the user's, where Corral's packages are. Corral loads anyway (r/profile.R),
    // its variables pane works (jsonlite from the user's library), and the project's
    // .libPaths() stay renv's alone. No R_PROFILE_USER of the test's own here, so the
    // project's .Rprofile is the one R would read.
    let live = Live::start_full("renv", &[("R_PROFILE_USER", "")], |proj| {
        let out = Command::new("Rscript").current_dir(proj)
            .args(["--no-init-file", "-e", "renv::init(bare = TRUE, restart = FALSE)"]).output().unwrap();
        assert!(out.status.success(), "renv::init: {}", String::from_utf8_lossy(&out.stderr));
        assert!(proj.join(".Rprofile").exists(), "renv made no .Rprofile");
    });
    let (code, text) = live.eval(&["--lang", "r", "in_renv_project <- 42"]);
    assert_eq!(code, 0, "{text}");
    wait_for(Duration::from_secs(10), "the object in the variables pane", || {
        String::from_utf8_lossy(&live.corral(&["vars", "--json"]).stdout).contains("in_renv_project")
    });
    let probe = r#"cat(sep = "", "renv first: ", grepl("renv", .libPaths()[1]),
        "; jsonlite: ", "jsonlite" %in% loadedNamespaces(),
        "; user library added: ", any(normalizePath(strsplit(Sys.getenv("CORRAL_R_LIBS_USER"), ":")[[1]], mustWork = FALSE) %in%
                                      normalizePath(.libPaths(), mustWork = FALSE)), "\n")"#;
    let (code, text) = live.eval(&["--lang", "r", probe]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("renv first: TRUE; jsonlite: TRUE; user library added: FALSE"), "{text}");
}

#[test]
#[ignore]
fn vars_follow_the_console_in_view() {
    let live = Live::start("varsview");
    let (code, text) = live.eval(&["--lang", "r", "r_only <- 1"]);
    assert_eq!(code, 0, "{text}");
    let (code, text) = live.eval(&["--lang", "python", "py_only = 2"]);
    assert_eq!(code, 0, "{text}");
    let vars = || String::from_utf8_lossy(&live.corral(&["vars", "--json"]).stdout).to_string();
    wait_for(Duration::from_secs(10), "Python's objects, without --lang", || {
        let text = vars();
        text.contains("py_only") && !text.contains("r_only")
    });
    let (code, text) = live.eval(&["--lang", "r", "r_again <- 3"]);
    assert_eq!(code, 0, "{text}");
    wait_for(Duration::from_secs(10), "R's objects again, without --lang", || {
        let text = vars();
        text.contains("r_again") && !text.contains("py_only")
    });
    // --lang still picks a console, whichever is in view.
    let text = String::from_utf8_lossy(&live.corral(&["vars", "--json", "--lang", "python"]).stdout).to_string();
    assert!(text.contains("py_only") && !text.contains("r_only"), "{text}");
}

/// In a Python project, code and SQL without `--lang` run in the Python console its layout
/// opens, in `corral run -e` too, and no R console starts; `--lang r` starts one, and then
/// what comes without a language goes there, until Python is back in view.
#[test]
#[ignore]
fn code_without_a_language_follows_the_project_and_the_console_in_view() {
    let mut live = Live::start("nolang");
    let proj = live.dir.join("pyproj");
    std::fs::create_dir_all(&proj).unwrap();
    std::fs::write(proj.join("requirements.txt"), "").unwrap();
    let created = live.run("herdr", &["workspace", "create", "--cwd", proj.to_str().unwrap()]);
    live.workspace = field(&created, "workspace_id").expect("no workspace");
    let corral = |args: &[&str]| {
        let out = live.command("corral").current_dir(&proj).args(args).output().unwrap();
        (out.status.code(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
    };
    let (code, text) = corral(&["layout", "--editor", ""]);
    assert!(code == Some(0) && text.contains(r#""lang":"python""#), "{text}");
    wait_for(Duration::from_secs(90), "the Python console", || corral(&["eval", "--check"]).0 == Some(0));
    let python = "import sys; print('in', sys.implementation.name)";
    let (code, text) = corral(&["eval", python]);
    assert!(code == Some(0) && text.contains("in cpython"), "{text}");
    let (code, text) = corral(&["eval", "--lang", "sql", "SELECT 6 * 7 AS answer"]);
    assert!(code == Some(0) && text.contains("42"), "{text}");
    let (code, text) = corral(&["run", "-e", python]);
    assert!(code == Some(0) && text.contains("in cpython"), "{text}");
    let panes = || live.run("herdr", &["pane", "list", "--workspace", &live.workspace]);
    assert!(panes().contains("corral:python") && !panes().contains("corral:r\""), "an R console started: {}", panes());
    let (code, text) = corral(&["eval", "--lang", "r", "cat('in', R.version$language, '\\n')"]);
    assert!(code == Some(0) && text.contains("in R"), "{text}");
    let (code, text) = corral(&["eval", "cat('still in', R.version$language, '\\n')"]);
    assert!(code == Some(0) && text.contains("still in R"), "{text}");
    let (code, text) = corral(&["switch", "python"]);
    assert_eq!(code, Some(0), "{text}");
    let (code, text) = corral(&["eval", python]);
    assert!(code == Some(0) && text.contains("in cpython"), "{text}");
}

/// In the variables pane a search keeps letters for itself, so `m` is part of what you
/// type there: Ctrl+O opens the table the search selected in Mirador (Ctrl+M can't, a
/// terminal sends it as Enter), and the search ends with its filter kept.
#[test]
#[ignore]
fn ctrl_o_opens_the_searched_table_in_mirador() {
    let live = Live::start("varsctrlo");
    let (code, text) = live.eval(&["costs <- data.frame(b = 1); sales_2024 <- data.frame(a = 1:3)"]);
    assert_eq!(code, 0, "{text}");
    live.wait_screen(&live.vars, &["sales_2024"]);
    live.run("herdr", &["pane", "send-text", &live.vars, "/sales"]);
    live.wait_screen(&live.vars, &["/sales", "ctrl+o Mirador"]);
    live.run("herdr", &["pane", "send-keys", &live.vars, "ctrl+o"]);
    live.wait_screen(&live.console, &["View(`sales_2024`, mirador = TRUE)"]);
}

/// SQL runs in the console in view, R or Python, on DuckDB: the session's data
/// frames are tables by name, the result stays as a data frame (sql_result, or the
/// name a `-- name:` line gives it), and a mistake comes back as DuckDB's error.
#[test]
#[ignore]
fn sql_runs_in_the_session_in_r_and_python() {
    let live = Live::start("sql");
    // A home without ~/.duckdb, as on a new machine: R's duckdb 2 would ask there
    // whether to create it, and the console would wait for an answer.
    let (code, text) = live.eval(&["--lang", "r", "Sys.setenv(HOME = file.path(tempdir(), 'home')); dir.create(Sys.getenv('HOME'))"]);
    assert_eq!(code, 0, "{text}");
    let (code, text) = live.eval(&["--lang", "r", "sales <- data.frame(region = c('North', 'South', 'North'), amount = c(10, 20, 5))"]);
    assert_eq!(code, 0, "{text}");
    let (code, text) = live.eval(&["--lang", "sql", "SELECT region, sum(amount) AS total FROM sales GROUP BY region ORDER BY region"]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("North") && text.contains("15") && text.contains("sql_result"), "{text}");
    // The audit log says it was SQL, and which console it ran in.
    let audit = String::from_utf8_lossy(&live.corral(&["audit", "--last", "1", "--json"]).stdout).to_string();
    assert!(audit.contains(r#""lang":"sql""#) && audit.contains(r#""console":"r""#), "{audit}");
    // A comment before the query: `-- name:` names the result, and sales is still found.
    let (code, text) = live.eval(&["--lang", "sql", "-- name: big\n-- the larger sales, and a longer comment to shift things\nSELECT * FROM sales WHERE amount > 8;\nCREATE TABLE kept AS SELECT 1 AS a"]);
    assert_eq!(code, 0, "{text}");
    let (_, text) = live.eval(&["--lang", "r", "cat(class(big), nrow(big), class(sql_result))"]);
    assert!(text.contains("data.frame 2 data.frame"), "{text}");
    let (_, text) = live.eval(&["--lang", "sql", "SELECT nope FROM nowhere"]);
    assert!(text.contains("nowhere"), "{text}");

    // Python, once its console is the one in view.
    let (code, text) = live.eval(&["--lang", "python", "import pyarrow as pa; trips = pa.table({'city': ['Lima', 'Quito', 'Lima'], 'km': [3, 4, 5]})"]);
    assert_eq!(code, 0, "{text}");
    let (code, text) = live.eval(&["--lang", "sql", "-- name: by_city\nSELECT city, sum(km) AS km FROM trips GROUP BY city ORDER BY city"]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("Lima") && text.contains("8") && text.contains("by_city"), "{text}");
    let (_, text) = live.eval(&["--lang", "python", "print(by_city.num_rows if hasattr(by_city, 'num_rows') else len(by_city))"]);
    assert!(text.contains('2'), "{text}");
}

/// An agent's SQL result comes with its columns, their types and a fingerprint of its
/// rows, the same whatever their order, in R and in Python; the audit log keeps the
/// fingerprint. Your console prints the rows as always; a result named before a statement
/// that fails gets its line too. In review, a request with SQL results waits for you even
/// when its code printed nothing, and a restricted output gets neither the line nor, in
/// the log, the fingerprint.
#[test]
#[ignore]
fn sql_results_come_with_types_and_a_fingerprint() {
    let live = Live::start("sqlprint");
    let fingerprint = |text: &str, name: &str| -> String {
        let line = text.lines().find(|l| l.starts_with(&format!("[corral] {name}: "))).unwrap_or_else(|| panic!("no line for {name}:\n{text}"));
        let fp = line.rsplit(' ').next().unwrap().to_string();
        assert!(fp.len() == 16 && fp.chars().all(|c| c.is_ascii_hexdigit()), "{line}");
        fp
    };
    let (code, text) = live.eval(&["--lang", "r", "sales <- data.frame(region = c('North', 'South', 'North'), amount = c(10, 20, 5))"]);
    assert_eq!(code, 0, "{text}");
    let (code, text) = live.eval(&["--lang", "sql", "SELECT region, sum(amount) AS total FROM sales GROUP BY region ORDER BY region"]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("[corral] sql_result: 2 rows × 2 columns (region VARCHAR, total DOUBLE); fingerprint "), "{text}");
    let fp = fingerprint(&text, "sql_result");
    // The same rows in another order, and next to a named result.
    let (_, text) = live.eval(&["--lang", "sql", "SELECT region, sum(amount) AS total FROM sales GROUP BY region ORDER BY region DESC"]);
    assert_eq!(fingerprint(&text, "sql_result"), fp, "{text}");
    let (_, text) = live.eval(&["--lang", "sql", "-- name: small\nSELECT * FROM sales WHERE amount < 8;\nSELECT region, sum(amount) AS total FROM sales GROUP BY region"]);
    assert!(text.contains("[corral] small: 1 row × 2 columns (region VARCHAR, amount DOUBLE)"), "{text}");
    assert_eq!(fingerprint(&text, "sql_result"), fp, "{text}");
    let audit = String::from_utf8_lossy(&live.corral(&["audit", "--last", "1", "--json"]).stdout).to_string();
    assert!(audit.contains(&format!(r#""name":"sql_result","rows":2,"columns":2,"fingerprint":"{fp}""#)), "{audit}");
    // Other rows, another fingerprint; corral_sql() in the agent's R code gets the line too.
    let (_, text) = live.eval(&["--lang", "r", "sales$amount[1] <- 11; corral_sql('SELECT region, sum(amount) AS total FROM sales GROUP BY region')"]);
    assert_ne!(fingerprint(&text, "sql_result"), fp, "{text}");
    let (code, text) = live.eval(&["--lang", "sql", "-- name: kept\nSELECT 1 AS n;\nSELECT * FROM missing_table"]);
    assert_ne!(code, 0, "{text}");
    assert!(text.contains("missing_table") && text.contains("[corral] kept: 1 row × 1 column (n INTEGER)"), "{text}");
    // The console printed the rows, and nothing of this.
    let eval_dir = live.session_dir("r").unwrap().join("eval");
    for f in std::fs::read_dir(&eval_dir).unwrap().flatten().map(|d| d.path()).filter(|p| p.extension().is_some_and(|x| x == "out")) {
        let out = std::fs::read_to_string(&f).unwrap();
        assert!(!out.contains("[corral]") && !out.contains("fingerprint"), "{}:\n{out}", f.display());
    }

    // Python, once its console is the one in view.
    let (code, text) = live.eval(&["--lang", "python", "import pyarrow as pa; trips = pa.table({'city': ['Lima', 'Quito', 'Lima'], 'km': [3, 4, 5]})"]);
    assert_eq!(code, 0, "{text}");
    let (code, text) = live.eval(&["--lang", "sql", "-- name: by_city\nSELECT city, sum(km) AS km FROM trips GROUP BY city ORDER BY city"]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("[corral] by_city: 2 rows × 2 columns (city VARCHAR, km "), "{text}");
    let fp = fingerprint(&text, "by_city");
    let (_, text) = live.eval(&["--lang", "sql", "-- name: by_city\nSELECT city, sum(km) AS km FROM trips GROUP BY city ORDER BY city DESC"]);
    assert_eq!(fingerprint(&text, "by_city"), fp, "{text}");
    let (code, text) = live.eval(&["--lang", "sql", "-- name: kept\nSELECT 1 AS n;\nSELECT * FROM missing_table"]);
    assert_ne!(code, 0, "{text}");
    assert!(text.contains("missing_table") && text.contains("[corral] kept: 1 row × 1 column (n INTEGER)"), "{text}");

    // Review: code that prints nothing still shows you its SQL results first, and a
    // result you keep gives the agent no fingerprint.
    live.link_plugin();
    live.config(r#"{"agents":"on","agent_output":"review","update_check":"off"}"#);
    let quiet = "import contextlib, io\nwith contextlib.redirect_stdout(io.StringIO()):\n    corral_sql('SELECT city, sum(km) AS km FROM trips GROUP BY city')";
    let (code, text) = std::thread::scope(|s| {
        let asked = s.spawn(|| live.eval(&["--lang", "python", quiet]));
        let request = live.answer_popup(&[], "keep");
        assert!(request.contains(&fp), "{request}");
        asked.join().unwrap()
    });
    assert_eq!(code, 0, "{text}");
    assert!(!text.contains(&fp) && !text.contains("fingerprint"), "{text}");

    // Restricted output: the agent gets no line, and the log no fingerprint.
    live.config(r#"{"agents":"on","agent_output":"structure","update_check":"off"}"#);
    let (code, text) = live.eval(&["--lang", "sql", "SELECT city, sum(km) AS km FROM trips GROUP BY city"]);
    assert_eq!(code, 0, "{text}");
    assert!(!text.contains(&fp) && !text.contains("fingerprint"), "{text}");
    let audit = String::from_utf8_lossy(&live.corral(&["audit", "--last", "1", "--json"]).stdout).to_string();
    assert!(audit.contains(r#""output":"structure""#) && !audit.contains("fingerprint"), "{audit}");
}

/// One SQL file gives the same results in R and in Python. R splits statements
/// with its own expression and Python with DuckDB's parser, so the file holds what
/// could tell them apart: a semicolon in every kind of string, escaped quotes,
/// nested block comments, a CTE, DDL, a file written and read back, and several
/// `-- name:` results.
#[test]
#[ignore]
fn sql_gives_the_same_results_in_r_and_python() {
    let live = Live::start("sqlsame");
    let dir = live.dir.join("proj");
    let file = dir.join("battery.sql");
    std::fs::write(&file, format!(r#"-- A semicolon in every kind of string, and in a name.
-- name: strings
SELECT 'a;b' AS plain, 'it''s; here' AS doubled, $$c;d$$ AS dollar, $tag$e;f$tag$ AS tagged,
       E'g\'h;i' AS escaped, "col;name" FROM (SELECT 1 AS "col;name");
/* a block comment; with a semicolon
   over two lines /* and one inside; */ still the comment; */
-- name: cte
WITH x AS (SELECT range AS n FROM range(5))
SELECT sum(n)::BIGINT AS total, count(*)::BIGINT AS n FROM x;
CREATE TABLE t AS SELECT range::BIGINT AS id, 'r' || range AS label FROM range(3);
COPY t TO '{dir}/t.parquet' (FORMAT parquet);
-- name: from_file
SELECT * FROM '{dir}/t.parquet' ORDER BY id;
-- name: last
SELECT count(*)::BIGINT AS n FROM t;
"#, dir = dir.display())).unwrap();
    let names = ["strings", "cte", "from_file", "last"];
    let json_of = |text: &str| text.lines().find_map(|l| l.strip_prefix("JSON:")).map(str::trim).unwrap_or("").to_string();

    let (code, text) = live.eval(&["--lang", "sql", "--file", file.to_str().unwrap()]);
    assert_eq!(code, 0, "{text}");
    let list = names.iter().map(|n| format!("'{n}'")).collect::<Vec<_>>().join(", ");
    let (_, text) = live.eval(&["--lang", "r", &format!("cat('JSON:', jsonlite::toJSON(mget(c({list})), dataframe = 'rows', digits = NA), '\\n')")]);
    let in_r = json_of(&text);

    let (code, text) = live.eval(&["--lang", "python", "1"]);
    assert_eq!(code, 0, "{text}");
    let (code, text) = live.eval(&["--lang", "sql", "--file", file.to_str().unwrap()]);
    assert_eq!(code, 0, "{text}");
    let rows = "(lambda v: v.to_pylist() if hasattr(v, 'to_pylist') else (v.to_dicts() if hasattr(v, 'to_dicts') else v.to_dict('records')))";
    let (_, text) = live.eval(&["--lang", "python", &format!("import json; print('JSON:', json.dumps({{n: {rows}(globals()[n]) for n in [{list}]}}, default=str))")]);
    let in_python = json_of(&text);

    assert!(!in_r.is_empty() && !in_python.is_empty(), "R: {in_r}\nPython: {in_python}");
    let same = Command::new("python3").args(["-I", "-c", "import json, sys; sys.exit(0 if json.loads(sys.argv[1]) == json.loads(sys.argv[2]) else 1)", &in_r, &in_python])
        .status().unwrap().success();
    assert!(same, "different results\nR:      {in_r}\nPython: {in_python}");
    assert!(in_r.contains(r#""escaped":"g'h;i""#) && in_r.contains(r#""total":10"#), "{in_r}");
}

/// Python: past the timeout the code keeps running; Ctrl+C stops it and the
/// objects stay.
#[test]
#[ignore]
fn python_timeout_and_ctrl_c() {
    let live = Live::start("pyint");
    assert_eq!(live.eval(&["--lang", "python", "y = 7"]).0, 0);
    let (code, text) = live.eval(&["--lang", "python", "--timeout", "1", "import time; time.sleep(3); print('slow done')"]);
    assert_eq!(code, 2, "{text}");
    let file = text.rsplit("will be in ").next().unwrap().trim().to_string();
    let (code, text) = live.eval(&["--lang", "python", "print('next')"]);
    assert_eq!(code, 0, "{text}");
    assert!(std::fs::read_to_string(&file).unwrap_or_default().contains("slow done"), "{file}");

    let (code, text) = live.eval(&["--lang", "python", "--timeout", "1", "import time; time.sleep(60)"]);
    assert_eq!(code, 2, "{text}");
    let (_, pane) = live.session("python").expect("no Python session");
    let pressed = Instant::now();
    live.run("herdr", &["pane", "send-keys", &pane, "ctrl+c"]);
    let (code, text) = live.eval(&["--lang", "python", "--wait-idle", "10", "print('y =', y)"]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("y = 7"), "{text}");
    assert!(pressed.elapsed() < Duration::from_secs(10), "it took {:?}", pressed.elapsed());
}

/// Python: a crash in the middle of a request is reported at once, and the
/// next request starts a new console.
#[test]
#[ignore]
fn python_crash_is_reported_at_once() {
    let live = Live::start("pycrash");
    assert_eq!(live.eval(&["--lang", "python", "z = 1"]).0, 0);
    let (pid, _) = live.session("python").expect("no Python session");
    let started = Instant::now();
    let (code, text) = std::thread::scope(|s| {
        let request = s.spawn(|| live.eval(&["--lang", "python", "--timeout", "60", "import time; print('started'); time.sleep(30)"]));
        std::thread::sleep(Duration::from_millis(1500));
        Command::new("kill").args(["-9", &pid.to_string()]).status().unwrap();
        request.join().unwrap()
    });
    assert_eq!(code, 1, "{text}");
    assert!(text.contains("console ended"), "{text}");
    assert!(started.elapsed() < Duration::from_secs(10), "the agent waited {:?}", started.elapsed());
    let (code, text) = live.eval(&["--lang", "python", "print('fresh')"]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("fresh"), "{text}");
    assert_ne!(live.session("python").map(|s| s.0), Some(pid));
}

/// Python: the variables are never read half-written while they change.
#[test]
#[ignore]
fn python_variables_are_never_read_half_written() {
    let live = Live::start("pyvars");
    assert_eq!(live.eval(&["--lang", "python", "pass"]).0, 0);
    let stop = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|s| {
        let writer = s.spawn(|| {
            for i in 0..15 {
                let code = format!("v{i} = list(range({}))", 1000 * (i + 1));
                let (status, text) = live.eval(&["--lang", "python", &code]);
                assert_eq!(status, 0, "{text}");
            }
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
        });
        let mut reads = 0;
        while !stop.load(std::sync::atomic::Ordering::Relaxed) {
            let out = live.corral(&["vars", "--json", "--lang", "python"]);
            let text = String::from_utf8_lossy(&out.stdout);
            assert!(out.status.success(), "corral vars: {}", String::from_utf8_lossy(&out.stderr));
            assert!(text.trim_start().starts_with('{') && text.trim_end().ends_with('}'), "read {reads}: {text}");
            reads += 1;
        }
        writer.join().unwrap();
        assert!(reads > 5, "only {reads} reads");
    });
}

/// The editor's R language server is Ark's, reached through the console's
/// kernel: the bridge checks the kernel's signed answer and then answers LSP.
#[test]
#[ignore]
fn the_editors_language_server_reaches_ark() {
    use std::io::{Read, Write};
    let live = Live::start("lsp");
    let mut lsp = live.command("corral").args(["_lsp", "r"])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
    let body = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"processId":null,"rootUri":null,"capabilities":{}}}"#;
    lsp.stdin.as_mut().unwrap().write_all(format!("Content-Length: {}\r\n\r\n{body}", body.len()).as_bytes()).unwrap();
    let mut stdout = lsp.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut seen = String::new();
        let mut buf = [0u8; 4096];
        while let Ok(n) = stdout.read(&mut buf) {
            if n == 0 {
                break;
            }
            seen.push_str(&String::from_utf8_lossy(&buf[..n]));
            if seen.contains(r#""result":{"capabilities""#) {
                break;
            }
        }
        let _ = tx.send(seen);
    });
    let answer = rx.recv_timeout(Duration::from_secs(30)).unwrap_or_default();
    let _ = lsp.kill();
    let _ = lsp.wait();
    assert!(answer.starts_with("Content-Length:") && answer.contains(r#""result":{"capabilities""#), "the language server said: {answer}");
}

#[test]
#[ignore]
fn ark_listens_only_in_corrals_folder() {
    // On TCP, any user on the machine could subscribe to Ark's IOPub on 127.0.0.1 and read
    // the code and what R prints (the key signs messages, it doesn't hide them). Ark's
    // channels are Unix sockets in Corral's own folder, which only this user can open.
    let live = Live::start("ark-sockets");
    let folder = live.dir.join("state/corral/ark");
    let conn = std::fs::read_dir(&folder).unwrap().flatten().map(|e| e.path())
        .find(|p| p.extension().and_then(|x| x.to_str()) == Some("json")).expect("a connection file");
    let text = std::fs::read_to_string(&conn).unwrap();
    assert!(text.contains(r#""transport":"ipc""#), "{text}");
    let base = conn.with_extension("");
    assert!(text.contains(&format!(r#""ip":"{}""#, base.display())), "{text}");
    for port in 1..=4 {
        let socket = format!("{}:{port}", base.display());
        let kind = std::fs::metadata(&socket).map(|m| std::os::unix::fs::FileTypeExt::is_socket(&m.file_type()));
        assert_eq!(kind.ok(), Some(true), "{socket} is a socket");
    }
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(live.dir.join("state/corral")).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o700, "Corral's folder is private");
    // And Ark has no TCP port open.
    let ark = std::fs::read_dir("/proc").unwrap().flatten()
        .find(|e| std::fs::read(e.path().join("cmdline")).map(|c| String::from_utf8_lossy(&c).contains(&*conn.to_string_lossy())).unwrap_or(false))
        .expect("Ark's process").path();
    let sockets: Vec<String> = std::fs::read_dir(ark.join("fd")).unwrap().flatten()
        .filter_map(|f| std::fs::read_link(f.path()).ok()).map(|l| l.to_string_lossy().into_owned())
        .filter_map(|l| l.strip_prefix("socket:[").and_then(|r| r.strip_suffix(']')).map(String::from)).collect();
    let tcp = ["tcp", "tcp6"].iter().filter_map(|t| std::fs::read_to_string(ark.join("net").join(t)).ok()).collect::<String>();
    let open: Vec<&str> = tcp.lines().skip(1).filter(|l| sockets.iter().any(|s| l.split_whitespace().nth(9) == Some(s))).collect();
    assert!(open.is_empty(), "Ark has TCP sockets: {open:?}");
    // The console still works through them.
    let (code, out) = live.eval(&["cat(6 * 7)"]);
    assert!(code == 0 && out.contains("42"), "{out}");
}
#[test]
#[ignore]
fn checkpoints_off_leaves_no_copy_on_disk() {
    // Turning checkpoints off deletes the copies of consoles that have ended at once, and
    // each running console's own at its next command, in R and in Python. Turned on
    // again, the next copy is a whole one, not only what changed since: every object,
    // and the plots and figures drawn before, without drawing them again.
    let live = Live::start_with("ckoff", &[("CORRAL_BROWSER", "print")]);
    let startup = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().join("py/startup.py");
    live.config(&format!(r#"{{"agents":"on","update_check":"off","python_console":"uv run --with ipython --with cloudpickle --with pyarrow --with duckdb --with matplotlib ipython --no-banner -i {}"}}"#,
                         startup.display()));
    assert_eq!(live.eval(&["kept_r <- 1:10; other_r <- letters; plot(1:10)"]).0, 0);
    live.wait_checkpoint("r", &["kept_r", "other_r"]);
    let code = "import matplotlib.pyplot as plt\nkept_py = list(range(10))\nplt.figure(); plt.plot([1, 2, 3]); plt.show()";
    let (status, text) = live.eval(&["--lang", "python", "--timeout", "180", code]);
    assert_eq!(status, 0, "{text}");
    live.wait_checkpoint("python", &["kept_py"]);
    let (r_dir, _) = live.checkpoint("r");
    let (py_dir, _) = live.checkpoint("python");
    wait_for(Duration::from_secs(30), "the plot and the figure in the copies", || {
        count(&r_dir.join("plots"), "png") == 1 && count(&py_dir.join("plots"), "png") == 1
    });
    // Copies left by two consoles that crashed: pids nobody has.
    let root = live.dir.join("state/corral/checkpoints");
    for name in ["r-w9-p9-999999999", "py-w9-p9-999999998"] {
        std::fs::create_dir_all(root.join(name)).unwrap();
        std::fs::write(root.join(name).join("index.json"), "{}").unwrap();
    }
    let out = live.corral(&["config", "checkpoints", "off"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(!root.join("r-w9-p9-999999999").exists() && !root.join("py-w9-p9-999999998").exists(),
            "the copies of consoles that ended go at once");
    assert!(r_dir.is_dir() && py_dir.is_dir(), "a running console's copy waits for its next command");
    assert_eq!(live.eval(&["--lang", "r", "invisible(1)"]).0, 0);
    assert_eq!(live.eval(&["--lang", "python", "1"]).0, 0);
    wait_for(Duration::from_secs(10), "each console's own copy gone", || !r_dir.exists() && !py_dir.exists());
    // On again: every object, the ones from before included.
    let out = live.corral(&["config", "checkpoints", "on"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(live.eval(&["--lang", "r", "new_r <- 2"]).0, 0);
    live.wait_checkpoint("r", &["kept_r", "other_r", "new_r"]);
    assert_eq!(live.eval(&["--lang", "python", "new_py = 3"]).0, 0);
    live.wait_checkpoint("python", &["kept_py", "new_py"]);
    wait_for(Duration::from_secs(30), "the plot and the figure back in the copies", || {
        count(&r_dir.join("plots"), "png") == 1 && count(&py_dir.join("plots"), "png") == 1
    });
}

/// Resident memory of a process, in MB.
fn rss_mb(pid: i64) -> f64 {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap_or_default();
    status.lines().find(|l| l.starts_with("VmRSS:"))
        .and_then(|l| l.split_whitespace().nth(1)?.parse::<f64>().ok()).unwrap_or(0.0) / 1024.0
}

/// The most resident memory a process has had since `reset_peak`, in MB: the kernel's
/// high-water mark, which moves only when the process sets a new high, whenever it is
/// read. A peak it can't read fails here instead of passing as 0 MB.
fn peak_mb(pid: i64) -> f64 {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap_or_else(|e| panic!("/proc/{pid}/status: {e}"));
    status.lines().find_map(|l| l.strip_prefix("VmHWM:")?.split_whitespace().next()?.parse::<f64>().ok())
        .unwrap_or_else(|| panic!("no VmHWM in /proc/{pid}/status")) / 1024.0
}

/// Start the high-water mark over from what the process holds now.
fn reset_peak(pid: i64) {
    std::fs::write(format!("/proc/{pid}/clear_refs"), "5").unwrap_or_else(|e| panic!("reset the peak of {pid}: {e}"));
}

/// Children of `pid` that ended and nobody collected.
fn zombies_of(pid: i64) -> usize {
    std::fs::read_dir("/proc").unwrap().flatten()
        .filter_map(|e| std::fs::read_to_string(e.path().join("stat")).ok())
        .filter(|stat| {
            let rest: Vec<&str> = stat.rsplit_once(')').map(|(_, r)| r.split_whitespace().collect()).unwrap_or_default();
            rest.first() == Some(&"Z") && rest.get(1).and_then(|p| p.parse::<i64>().ok()) == Some(pid)
        })
        .count()
}

fn folder_mb(dir: &Path) -> f64 {
    std::fs::read_dir(dir).map(|r| r.flatten().filter_map(|e| e.metadata().ok()).map(|m| m.len()).sum::<u64>()).unwrap_or(0) as f64 / 1048576.0
}

/// After a crash, R's objects come back as they were: a big table, a function,
/// a model, the packages attached, and a change made in place. A connection
/// can't come back, and the console says so.
#[test]
#[ignore]
fn r_objects_survive_a_crash() {
    let live = Live::start_with("rkeep", &[("CORRAL_CHECKPOINT_EVERY", "2")]);
    let code = r#"library(tools); set.seed(1); big <- data.frame(id = seq_len(1e6), x = rnorm(1e6), g = sample(letters, 1e6, TRUE));
        f <- function(x) x * 2; m <- lm(x ~ g, big[1:1000, ]); v <- numeric(10); con <- file(tempfile(), "w");
        check <- c(sum(big$x), coef(m)[[1]]); cat("ok\n")"#;
    assert_eq!(live.eval(&[code]).0, 0);
    live.wait_checkpoint("r", &["big", "f", "m", "v", "check"]);
    // A change in place keeps the object's address: the minute pass (2 s here) catches it.
    assert_eq!(live.eval(&["v[1] <- 5"]).0, 0);
    std::thread::sleep(Duration::from_millis(2500));
    assert_eq!(live.eval(&["invisible(1)"]).0, 0);
    std::thread::sleep(Duration::from_millis(1500));
    std::thread::sleep(Duration::from_secs(3)); // older than 5 s: the console starts R again by itself
    let old = live.kernel_pid();
    Command::new("kill").args(["-9", &old.to_string()]).status().unwrap();
    wait_for(Duration::from_secs(60), "a new R session", || live.session("r").is_some_and(|(p, _)| p != old));
    let (code, text) = live.eval(&[r#"cat("same:", isTRUE(all.equal(check, c(sum(big$x), coef(m)[[1]]))), f(21), v[1],
        "package:tools" %in% search(), exists("con"), "\n")"#]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("same: TRUE 42 5 TRUE FALSE"), "{text}");
    live.wait_screen(&live.console, &["R ended unexpectedly: it was stopped from outside (signal 9)", "Back in",
                                      "with 5 objects (big, check, f, m, v) and 1 package (tools)", "con (a connection)"]);
    // Said before the first command after the crash printed anything.
    live.wait_screen(&live.console, &["same: TRUE 42 5"]);
    let screen: String = live.screen(&live.console).split_whitespace().collect();
    let (notice, output) = (screen.find("Backin"), screen.find("same:TRUE"));
    assert!(matches!((notice, output), (Some(n), Some(o)) if n < o), "the notice came after the command:\n{screen}");
}

/// Every new plot reaches the agent, and at once. httpgd at times answers in full and then
/// keeps the connection open for seconds: Corral read until it closed, gave up at its 10 s
/// timeout with the answer lost, and the agent got no plot (7 of 20 with 0.3.2), so it went
/// looking for the image on disk. Twenty plots in a row, each with output after it, as an
/// agent's request usually has: each must come back, numbered, in a few seconds.
#[test]
#[ignore]
fn every_new_plot_reaches_the_agent() {
    let live = Live::start_with("plotsall", &[("CORRAL_BROWSER", "print")]);
    for i in 1..=20 {
        let start = Instant::now();
        let (code, text) = live.eval(&[&format!("plot(1:{}, main = \"plot {i}\"); x <- {i}; x", i + 2)]);
        assert_eq!(code, 0, "{text}");
        assert!(text.contains(&format!("[corral] plot {i} saved to ")), "plot {i} didn't reach the agent:\n{text}");
        assert!(start.elapsed() < Duration::from_secs(8), "plot {i} took {:?} to reach the agent", start.elapsed());
    }
}

#[test]
#[ignore]
fn r_plots_survive_a_crash() {
    // A crash doesn't take R's plots: the checkpoint's copy keeps each one as a file,
    // and the next R in the project shows them first, in Mirador, before its own.
    let live = Live::start_with("rplots", &[("CORRAL_BROWSER", "print")]);
    let (code, text) = live.eval(&["plot(1:10); hist(c(1, 2, 2, 3, 3, 3)); invisible(0)"]);
    assert_eq!(code, 0, "{text}");
    let (dir, _) = live.checkpoint("r");
    wait_for(Duration::from_secs(30), "both plots in the checkpoint", || {
        count(&dir.join("plots"), "png") == 2 && count(&dir.join("plots"), "svg") == 2
    });
    std::thread::sleep(Duration::from_secs(6)); // older than 5 s: the console starts R again by itself
    let old = live.kernel_pid();
    crash(old);
    let end = Instant::now() + Duration::from_secs(60);
    while !live.session("r").is_some_and(|(p, _)| p != old) {
        assert!(Instant::now() < end, "no new R session after 60 s; the console shows:\n{}", live.screen(&live.console));
        std::thread::sleep(Duration::from_millis(200));
    }
    live.wait_screen(&live.console, &["Back in", "with 2 plots, first in Mirador"]);
    let (new_dir, _) = live.checkpoint("r");
    assert_eq!(count(&new_dir.join("kept"), "png"), 2, "{new_dir:?}");
    // Mirador lists them and serves them before the new R draws anything.
    let (port, token) = live.mirador();
    let sid = live.session_id("r");
    let (status, body) = mirador_get(port, &format!("/api/plots?session={sid}&token={token}"));
    let list = String::from_utf8_lossy(&body).to_string();
    assert!(status.contains("200") && list.contains("kept-k0001") && list.contains("kept-k0002"), "{status} {list}");
    let (status, png) = mirador_get(port, &format!("/api/plot?session={sid}&id=kept-k0001&renderer=png&token={token}"));
    assert!(status.contains("200") && png.starts_with(b"\x89PNG"), "{status}");
    let (status, svg) = mirador_get(port, &format!("/api/plot?session={sid}&id=kept-k0002&token={token}"));
    assert!(status.contains("200") && String::from_utf8_lossy(&svg).contains("<svg"), "{status}");
    // A new plot comes after them.
    assert_eq!(live.eval(&["plot(3:1)"]).0, 0);
    let list = String::from_utf8_lossy(&mirador_get(port, &format!("/api/plots?session={sid}&token={token}")).1).to_string();
    let kept2 = list.find("kept-k0002").unwrap_or(usize::MAX);
    assert!(list.matches("\"id\"").count() == 3 && kept2 < list.rfind("\"id\"").unwrap(), "{list}");
    // Removed in Mirador, a kept plot goes for good: both its files.
    let status = mirador_post(port, &format!("/api/plots/remove?token={token}"), &format!(r#"{{"session":"{sid}","index":0}}"#));
    assert!(status.contains("200"), "{status}");
    let list = String::from_utf8_lossy(&mirador_get(port, &format!("/api/plots?session={sid}&token={token}")).1).to_string();
    assert!(!list.contains("kept-k0001") && list.contains("kept-k0002"), "{list}");
    assert!(!new_dir.join("kept/k0001.png").exists() && !new_dir.join("kept/k0001.svg").exists(), "k0001 left files behind");
    let _ = live.corral(&["mirador", "--stop"]);
}

#[test]
#[ignore]
fn python_figures_survive_a_crash() {
    // Python's figures too: they are already drawn when shown, so the copy only writes
    // them, and the next Python in the project shows them first.
    let live = Live::start_with("pyplots", &[("CORRAL_BROWSER", "print")]);
    let startup = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().join("py/startup.py");
    live.config(&format!(r#"{{"agents":"on","update_check":"off","python_console":"uv run --with ipython --with cloudpickle --with pyarrow --with duckdb --with matplotlib ipython --no-banner -i {}"}}"#,
                         startup.display()));
    let code = "import matplotlib.pyplot as plt\nkeep = 41\nplt.figure(); plt.plot([1, 2, 3]); plt.show()\nplt.figure(); plt.bar(['a', 'b'], [2, 3]); plt.show()\nprint('drawn')";
    let (status, text) = live.eval(&["--lang", "python", "--timeout", "180", code]);
    assert_eq!(status, 0, "{text}");
    let (dir, _) = live.checkpoint("python");
    wait_for(Duration::from_secs(30), "both figures in the checkpoint", || count(&dir.join("plots"), "png") == 2);
    let (pid, _) = live.session("python").unwrap();
    crash(pid);
    let (status, text) = live.eval(&["--lang", "python", "--timeout", "180", "print('back', keep + 1)"]);
    assert!(status == 0 && text.contains("back 42"), "{text}");
    let (_, pane) = live.session("python").unwrap();
    live.wait_screen(&pane, &["Restored 1 objects", "And its 2 figures"]);
    let (port, token) = live.mirador();
    let sid = live.session_id("python");
    let list = String::from_utf8_lossy(&mirador_get(port, &format!("/api/plots?session={sid}&token={token}")).1).to_string();
    assert!(list.contains("kept-k0001") && list.contains("kept-k0002"), "{list}");
    let (status, png) = mirador_get(port, &format!("/api/plot?session={sid}&id=kept-k0002&renderer=png&token={token}"));
    assert!(status.contains("200") && png.starts_with(b"\x89PNG"), "{status}");
    let _ = live.corral(&["mirador", "--stop"]);
}

/// A figure an agent replaces (`corral eval --replace`) leaves the checkpoint too, so it
/// doesn't come back after a crash. In Python the checkpoint's copy writes the figures
/// at the end of the cell, before `corral eval` removes the old one.
#[test]
#[ignore]
fn replaced_figures_leave_the_checkpoint() {
    let live = Live::start_with("pyreplace", &[("CORRAL_BROWSER", "print")]);
    let startup = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().join("py/startup.py");
    live.config(&format!(r#"{{"agents":"on","update_check":"off","python_console":"uv run --with ipython --with cloudpickle --with pyarrow --with duckdb --with matplotlib ipython --no-banner -i {}"}}"#,
                         startup.display()));
    let draw = |n: i32, replace: bool| {
        let code = format!("import matplotlib.pyplot as plt\nplt.figure(); plt.plot([1, {n}]); plt.show()");
        let mut args = vec!["--lang", "python", "--timeout", "180"];
        if replace { args.push("--replace"); }
        args.push(&code);
        let (status, text) = live.eval(&args);
        assert_eq!(status, 0, "{text}");
        text
    };
    draw(2, false);
    let (dir, _) = live.checkpoint("python");
    let plots = dir.join("plots");
    wait_for(Duration::from_secs(30), "the first figure in the checkpoint", || count(&plots, "png") == 1);
    let first: Vec<_> = std::fs::read_dir(&plots).unwrap().flatten().map(|f| f.file_name()).filter(|n| n.to_string_lossy().ends_with(".png")).collect();
    let text = draw(3, true);
    assert!(text.contains("replaced 1 plot"), "{text}");
    std::thread::sleep(Duration::from_secs(2));
    let now: Vec<_> = std::fs::read_dir(&plots).unwrap().flatten().map(|f| f.file_name()).filter(|n| n.to_string_lossy().ends_with(".png")).collect();
    assert!(now.len() == 1 && !now.contains(&first[0]), "the replaced figure is still kept: before {first:?}, now {now:?}");
}

/// Python too, after a crash: values, a function defined in the session, an
/// instance of a class defined there, and a module imported under another name.
#[test]
#[ignore]
fn python_objects_survive_a_crash() {
    let live = Live::start("pykeep");
    let code = "import json as js, threading\nd = {'a': [1, 2, 3], 'b': 'text'}\ndef f(x):\n    return x * 2\nclass P:\n    def __init__(self, n): self.n = n\np = P(7)\nlk = threading.Lock()\nprint('ok')";
    let (status, text) = live.eval(&["--lang", "python", code]);
    assert_eq!(status, 0, "{text}");
    live.wait_checkpoint("python", &["d", "f", "p"]);
    let (pid, pane) = live.session("python").unwrap();
    crash(pid);
    let (status, text) = live.eval(&["--lang", "python", "print('same:', d['a'], f(21), p.n, js.dumps(1), 'lk' in dir())"]);
    assert_eq!(status, 0, "{text}");
    assert!(text.contains("same: [1, 2, 3] 42 7 1 False"), "{text}");
    live.wait_screen(&pane, &["Restored", "lk (lock)"]);
    // The crashed Python's temporary folder went when the new one started.
    let left: Vec<_> = std::fs::read_dir(std::env::temp_dir()).unwrap().flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(&format!("corral-py-{pid}-"))).collect();
    assert!(left.is_empty(), "the crashed Python's temporary folder is still there");
}

/// Closing on purpose starts clean: q() in R, and corral close.
#[test]
#[ignore]
fn closing_on_purpose_starts_clean() {
    let live = Live::start("clean");
    assert_eq!(live.eval(&["kept <- 1"]).0, 0);
    live.wait_checkpoint("r", &["kept"]);
    let (dir, _) = live.checkpoint("r");
    live.run("herdr", &["pane", "send-text", &live.console, "q('no')"]);
    live.run("herdr", &["pane", "send-keys", &live.console, "enter"]);
    wait_for(Duration::from_secs(10), "R to quit", || live.session("r").is_none());
    assert!(!dir.exists(), "q() left the checkpoint");
    let (code, text) = live.eval(&[r#"cat("kept exists:", exists("kept"), "\n")"#]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("kept exists: FALSE"), "{text}");

    assert_eq!(live.eval(&["kept <- 2"]).0, 0);
    live.wait_checkpoint("r", &["kept"]);
    live.run("corral", &["close"]);
    live.run("corral", &["layout", "--editor", ""]);
    wait_for(Duration::from_secs(60), "the R console", || live.corral(&["eval", "--check"]).status.success());
    let (code, text) = live.eval(&[r#"cat("kept exists:", exists("kept"), "\n")"#]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("kept exists: FALSE"), "after corral close: {text}");
}

/// The work Corral does after each command, as the console timed it
/// (CORRAL_TIMING), for the command a request just ran.
struct Timing(PathBuf);

impl Timing {
    fn lines(&self) -> Vec<f64> {
        std::fs::read_to_string(&self.0).unwrap_or_default().lines().filter_map(|l| l.trim().parse().ok()).collect()
    }

    /// Run `code` and return how long Corral's work after it kept the prompt waiting.
    fn after(&self, live: &Live, args: &[&str]) -> f64 {
        let before = self.lines().len();
        let (code, text) = live.eval(args);
        assert_eq!(code, 0, "{text}");
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            let lines = self.lines();
            if lines.len() > before {
                return *lines.last().unwrap();
            }
            assert!(Instant::now() < end, "no timing for {args:?}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

/// The 99th percentile and the maximum of times already sorted by stats(): the
/// pauses a median hides.
fn tail(v: &[f64]) -> (f64, f64) {
    (v[((v.len() - 1) as f64 * 0.99).round() as usize], v[v.len() - 1])
}

fn stats(v: &mut [f64]) -> (f64, f64, f64) {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let at = |q: f64| v[((v.len() - 1) as f64 * q).round() as usize];
    (at(0.5), at(0.1), at(0.9))
}

/// Requests alternating checkpoints off and on, for a command that changes
/// nothing and one that changes an object: the prompt's wait for each, in ms.
fn on_off(live: &Live, timing: &Timing, lang: &[&str], same: &str, change: &str, rounds: usize) -> [(f64, f64, f64); 4] {
    let mut t: [Vec<f64>; 4] = Default::default();
    for round in 0..rounds {
        for on in [round % 2 == 0, round % 2 == 1] {
            live.config(if on { r#"{"agents":"on"}"# } else { r#"{"agents":"on","checkpoints":"off"}"# });
            // The first command after switching carries what changed in the other mode.
            timing.after(live, &[lang, &[same]].concat());
            let k = if on { 1 } else { 0 };
            t[k].push(timing.after(live, &[lang, &[same]].concat()));
            t[2 + k].push(timing.after(live, &[lang, &[change]].concat()));
        }
    }
    live.config(r#"{"agents":"on"}"#);
    let names = ["changes nothing, off", "changes nothing, on ", "changes an object, off", "changes an object, on "];
    let mut out = [(0.0, 0.0, 0.0); 4];
    for (i, v) in t.iter_mut().enumerate() {
        out[i] = stats(v);
        println!("    {:<24} median {:6.2} ms  (p10 {:6.2}, p90 {:6.2})", names[i], out[i].0, out[i].1, out[i].2);
    }
    out
}

/// What checkpoints cost R, measured where the user waits: Corral's work after
/// each command, before the prompt comes back (timed inside R). Two session
/// sizes, checkpoints off and on alternating; then 200 commands with them off
/// and 200 with them on, for memory, leftover processes and disk.
/// What a person and an agent wait for, in milliseconds, to compare versions on one
/// machine: the layout until R is ready, `corral eval` (agents on and, from 0.3.3, the
/// balanced profile with a realistic analysis to read), `corral send` (what Ctrl+R runs)
/// and its result on screen, and the variables pane at rest (CPU and memory). Run it with
/// this build, and with another version's binary through CORRAL_BENCH_BIN:
///   cargo test --release --test live -- --ignored --nocapture latency_cost_report
#[test]
#[ignore]
fn latency_cost_report() {
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    let summary = |mut v: Vec<f64>| {
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let at = |q: f64| v[((v.len() - 1) as f64 * q).round() as usize];
        format!("median {:.1} ms, p90 {:.1} ms, min {:.1} ms (n={})", at(0.5), at(0.9), v[0], v.len())
    };
    let version = String::from_utf8_lossy(&Command::new(corral_under_test()).arg("--version").output().unwrap().stdout).to_string();
    println!("\n== {}", version.trim());
    let start = Instant::now();
    let live = Live::start("latency");
    println!("herdr, the layout and R ready: {:.0} ms", ms(start.elapsed()));
    for _ in 0..3 {
        assert_eq!(live.eval(&["invisible(1)"]).0, 0);
    }
    let timed = |n: usize, f: &dyn Fn()| -> Vec<f64> {
        (0..n).map(|_| { let t = Instant::now(); f(); ms(t.elapsed()) }).collect()
    };
    let eval_ok = |code: &str| { let (c, t) = live.eval(&[code]); assert_eq!(c, 0, "{t}"); };
    println!("corral eval, agents on: {}", summary(timed(30, &|| eval_ok("invisible(1)"))));
    // A realistic analysis request, sixty lines, nothing risky in it.
    let analysis: String = (0..15).map(|i| format!(
        "d{i} <- data.frame(x = rnorm(50), g = rep(c('a', 'b'), 25))\nm{i} <- aggregate(x ~ g, d{i}, mean)\nf{i} <- lm(x ~ g, d{i})\ns{i} <- summary(f{i})$r.squared\n")).collect();
    println!("corral eval, agents on, a 60-line analysis: {}", summary(timed(15, &|| eval_ok(&analysis))));
    if !version.contains(" 0.3.2 ") && !version.contains(" 0.3.1 ") {
        live.config(r#"{"agents":"balanced","update_check":"off"}"#);
        println!("corral eval, balanced: {}", summary(timed(30, &|| eval_ok("invisible(1)"))));
        println!("corral eval, balanced, a 60-line analysis: {}", summary(timed(15, &|| eval_ok(&analysis))));
        live.config(r#"{"agents":"on","update_check":"off"}"#);
    }
    // corral send: the command, and until its result shows in the console.
    let mut command = Vec::new();
    let mut on_screen = Vec::new();
    for i in 0..20 {
        let mark = format!("tick{i}x{}", std::process::id());
        let t = Instant::now();
        let out = live.send(&["--lang", "r", &format!("cat('{mark}', '\\n')")]);
        command.push(ms(t.elapsed()));
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let end = Instant::now() + Duration::from_secs(10);
        while !live.screen(&live.console).lines().any(|l| l.trim() == mark) {
            assert!(Instant::now() < end, "{mark} never showed");
        }
        on_screen.push(ms(t.elapsed()));
    }
    println!("corral send, the command: {}", summary(command));
    println!("corral send, until the result shows (read through herdr): {}", summary(on_screen));
    // The variables pane at rest: CPU over 20 seconds and its memory.
    let dir = live.dir.to_string_lossy().to_string();
    let pane = std::fs::read_dir("/proc").unwrap().flatten().filter_map(|e| e.file_name().to_str()?.parse::<i64>().ok())
        .find(|pid| {
            let cmd = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
            let cmd = String::from_utf8_lossy(&cmd).replace('\0', " ");
            let env = std::fs::read(format!("/proc/{pid}/environ")).unwrap_or_default();
            cmd.contains("vars --pane") && String::from_utf8_lossy(&env).contains(&dir)
        }).expect("the variables pane's process");
    let cpu = || {
        let stat = std::fs::read_to_string(format!("/proc/{pane}/stat")).unwrap();
        let f: Vec<u64> = stat.rsplit_once(')').unwrap().1.split_whitespace().skip(11).take(2).map(|v| v.parse().unwrap()).collect();
        f[0] + f[1]
    };
    let (c0, t0) = (cpu(), Instant::now());
    std::thread::sleep(Duration::from_secs(20));
    let ticks = (cpu() - c0) as f64 / 100.0;
    let rss = std::fs::read_to_string(format!("/proc/{pane}/status")).unwrap().lines()
        .find(|l| l.starts_with("VmRSS:")).unwrap().split_whitespace().nth(1).unwrap().parse::<f64>().unwrap() / 1024.0;
    println!("variables pane at rest: {:.2} % of one core, {:.1} MB", ticks / t0.elapsed().as_secs_f64() * 100.0, rss);
}

#[test]
#[ignore]
fn checkpoints_cost_report() {
    let file = PathBuf::from(format!("/tmp/corral-live-cost-{}/timing", std::process::id()));
    let live = Live::start_with("cost", &[("CORRAL_TIMING", file.to_str().unwrap())]);
    let timing = Timing(file);
    let pid = live.kernel_pid();
    let mut fork_cost = Vec::new();
    for (size, load) in [
        ("350 MB", r#"set.seed(2); a <- data.frame(id = seq_len(1e7), x = rnorm(1e7), g = sample(letters, 1e7, TRUE)); invisible(gc())"#),
        ("1.5 GB", r#"b <- data.frame(id = seq_len(4e7), y = runif(4e7), z = rnorm(4e7)); invisible(gc())"#),
    ] {
        assert_eq!(live.eval(&[load]).0, 0);
        live.wait_checkpoint("r", &["a"]);
        std::thread::sleep(Duration::from_secs(2));
        println!("\nR with about {size} ({:.0} MB in use):", rss_mb(pid));
        let r = on_off(&live, &timing, &[], "invisible(1)", "v <- runif(10)", 20);
        fork_cost.push((r[1].0 - r[0].0, r[3].0 - r[2].0));
    }
    assert_eq!(live.eval(&["rm(b); invisible(gc())"]).0, 0);
    // From here on, R's highest memory is the long session's, not the 1.5 GB table's.
    reset_peak(pid);

    // A long session: the same 200 commands four times, checkpoints off, on,
    // off, on. One in five changes a 1-million-row table.
    assert_eq!(live.eval(&["d <- data.frame(x = rnorm(1e6))"]).0, 0);
    let mut phases = Vec::new();
    for on in [false, true, false, true] {
        live.config(if on { r#"{"agents":"on"}"# } else { r#"{"agents":"on","checkpoints":"off"}"# });
        std::thread::sleep(Duration::from_secs(1));
        let (rss0, high0) = (rss_mb(pid), peak_mb(pid));
        let mut waits = Vec::new();
        for i in 0..200 {
            let code = match i % 5 { 0 => "d$x <- d$x + 1", 1 => "s <- summary(d$x)", _ => "invisible(nrow(d))" };
            waits.push(timing.after(&live, &[code]));
        }
        std::thread::sleep(Duration::from_secs(3));
        timing.after(&live, &["invisible(1)"]); // collects the last copy
        let (m, _, p90) = stats(&mut waits);
        let (p99, max) = tail(&waits);
        phases.push((on, rss0, rss_mb(pid), m, p90, zombies_of(pid), p99, max, high0, peak_mb(pid)));
    }
    // Then 1,000 more with checkpoints on: memory every 200 commands should level off.
    live.config(r#"{"agents":"on"}"#);
    let mut samples = vec![rss_mb(pid)];
    let mut highs = vec![peak_mb(pid)];
    let mut more = Vec::new();
    for i in 0..1000 {
        let code = match i % 5 { 0 => "d$x <- d$x + 1", 1 => "s <- summary(d$x)", _ => "invisible(nrow(d))" };
        more.push(timing.after(&live, &[code]));
        if i % 200 == 199 {
            samples.push(rss_mb(pid));
            highs.push(peak_mb(pid));
        }
    }
    let (dir, index) = live.checkpoint("r");
    // The objects as the checkpoint writes them: saveRDS() without compression is
    // serialize()'s bytes. On a line of its own, found by its label: corral eval may
    // print lines after the output (what it noted for the user), and a size it can't
    // read must fail here, not pass as 0 MB.
    let (code, text) = live.eval(&[r#"cat("serialized MB:", sum(vapply(ls(), function(n) length(serialize(get(n), NULL)), 0)) / 2^20, "\n")"#]);
    assert_eq!(code, 0, "{text}");
    let serialized: f64 = text.lines().find_map(|l| l.strip_prefix("serialized MB: ")?.trim().parse().ok())
        .unwrap_or_else(|| panic!("no size of the objects in {text:?}"));
    println!("\nLong session, 200 commands in each phase:");
    for (on, rss0, rss1, m, p90, z, p99, max, high0, high1) in &phases {
        println!("    checkpoints {:<3}  R {rss0:.0} -> {rss1:.0} MB, highest {high0:.0} -> {high1:.0} MB  wait median {m:.2} ms, p90 {p90:.2} ms, p99 {p99:.2} ms, max {max:.2} ms  leftover processes {z}",
                 if *on { "on" } else { "off" });
    }
    let (m, _, p90) = stats(&mut more);
    let (p99, max) = tail(&more);
    println!("    1,000 more, the wait: median {m:.2} ms, p90 {p90:.2} ms, p99 {p99:.2} ms, max {max:.2} ms");
    let mbs = |v: &[f64]| v.iter().map(|m| format!("{m:.0}")).collect::<Vec<_>>().join(" -> ");
    println!("    1,000 more with checkpoints on, R every 200: {}", mbs(&samples));
    println!("    1,000 more, R's highest so far every 200: {}", mbs(&highs));
    println!("    checkpoint on disk {:.0} MB; the objects, serialized: {serialized:.0} MB", folder_mb(&dir));
    // R hands memory back to the system at moments nobody controls, so a reading of
    // its memory lands anywhere under the session's ceiling, and a flat ceiling looked
    // like growth whenever the first readings landed low. The highest it has reached,
    // the long session's four phases included, moves only when R sets a new high: a
    // ceiling stops it, a leak keeps pushing it up. After the first 200 of these
    // commands, it should barely move.
    assert!(highs[5] <= highs[1] + 60.0, "memory kept growing, R's highest every 200 commands: {}", mbs(&highs));

    for (nothing, change) in &fork_cost {
        assert!(*nothing < 1.0, "a command that changes nothing waited {nothing:.2} ms more");
        assert!(*change < 40.0, "a command that changes an object waited {change:.2} ms more");
    }
    let (off, on) = (phases[2], phases[3]);
    assert!(on.5 <= 1, "{} copies were never collected", on.5);
    // The new highs each phase set, for the same reason: a phase with checkpoints off
    // that ended after R handed memory back would make the next one look like it grew more.
    assert!((on.9 - on.8) <= (off.9 - off.8) + 50.0, "memory grew more with checkpoints on: R's highest went {:.0} -> {:.0} MB off, {:.0} -> {:.0} MB on",
            off.8, off.9, on.8, on.9);
    assert!(folder_mb(&dir) <= serialized * 1.1 + 1.0, "the checkpoint holds more than the objects");
    assert!(index.split_whitespace().collect::<String>().contains("\"d\":{"), "the checkpoint lost d");
}

/// The same for Python: a session with about 400 MB in use.
#[test]
#[ignore]
fn python_checkpoints_cost_report() {
    let file = PathBuf::from(format!("/tmp/corral-live-pycost-{}/timing", std::process::id()));
    let live = Live::start_with("pycost", &[("CORRAL_TIMING", file.to_str().unwrap())]);
    let timing = Timing(file);
    let py = ["--lang", "python"];
    assert_eq!(live.eval(&[&py[..], &["big = list(range(10**7)); text = 'x' * 10**8"]].concat()).0, 0);
    live.wait_checkpoint("python", &["big", "text"]);
    let (pid, _) = live.session("python").unwrap();
    println!("\nPython with {:.0} MB in use:", rss_mb(pid));
    let r = on_off(&live, &timing, &py, "None", "v = [1, 2, 3]", 20);
    std::thread::sleep(Duration::from_secs(3));
    timing.after(&live, &[&py[..], &["None"]].concat());
    let z = zombies_of(pid);
    println!("    leftover processes {z}");
    assert!(r[1].0 - r[0].0 < 1.0, "a cell that changes nothing waited more");
    assert!(r[3].0 - r[2].0 < 40.0, "a cell that changes an object waited much more");
    assert!(z <= 1, "{z} copies were never collected");
}


/// CPU time a process has used, in seconds.
fn cpu_s(pid: i64) -> f64 {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
    let f: Vec<&str> = stat.rsplit_once(')').map(|(_, r)| r.split_whitespace().collect()).unwrap_or_default();
    let tick = |k: usize| f.get(k).and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
    (tick(11) + tick(12)) / 100.0
}

/// R starts its plot watcher again when it isn't running, and a process that only looks
/// like one (another session's watcher on a reused pid) doesn't count.
#[test]
#[ignore]
fn r_starts_its_plot_watcher_again() {
    let live = Live::start_with("rwatch", &[("CORRAL_BROWSER", "print")]);
    assert_eq!(live.eval(&["plot(1:3)"]).0, 0);
    let sid = live.session_id("r");
    let pid_file = live.dir.join(format!("state/corral/sessions/{sid}/keep-plots.pid"));
    let read_pid = || std::fs::read_to_string(&pid_file).ok().and_then(|p| p.trim().parse::<i64>().ok());
    wait_for(Duration::from_secs(10), "the watcher", || read_pid().is_some_and(alive));
    let first = read_pid().unwrap();
    // Another session's watcher on the pid R knows: R must not take it for its own.
    let mut other = Command::new("bash").args(["-c", "exec -a 'corral _keep-plots w0-p0-1 1' sleep 120"]).spawn().unwrap();
    wait_for(Duration::from_secs(5), "the look-alike", || std::fs::read(format!("/proc/{}/cmdline", other.id())).is_ok_and(|c| String::from_utf8_lossy(&c).contains("_keep-plots")));
    crash(first);
    std::fs::write(&pid_file, other.id().to_string()).unwrap();
    assert_eq!(live.eval(&["plot(3:1)"]).0, 0);
    wait_for(Duration::from_secs(10), "a new watcher for this session", || {
        read_pid().is_some_and(|p| p != other.id() as i64 && p != first && alive(p))
    });
    let _ = other.kill();
    let _ = other.wait();
}

/// What keeping R's plots costs (docs/performance.html#checkpoints-plots): the wait
/// after a command that draws, checkpoints off and on, the one watcher process
/// (`corral _keep-plots`) at rest, the time from a plot to its file, and the disk.
#[test]
#[ignore]
fn plots_checkpoint_cost_report() {
    let file = PathBuf::from(format!("/tmp/corral-live-plotcost-{}/timing", std::process::id()));
    let live = Live::start_with("plotcost", &[("CORRAL_TIMING", file.to_str().unwrap()), ("CORRAL_BROWSER", "print")]);
    let timing = Timing(file);
    let pid = live.kernel_pid();
    let sid = live.session_id("r");
    // As Ctrl+R sends it: `corral eval` would also ask httpgd for each new plot.
    let sent = |code: &str| -> f64 {
        let before = timing.lines().len();
        let out = live.send(&["--lang", "r", code]);
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        wait_for(Duration::from_secs(30), "the command's timing", || timing.lines().len() > before);
        *timing.lines().last().unwrap()
    };
    sent("plot(1:3)"); // starts httpgd, and with it the watcher
    std::thread::sleep(Duration::from_secs(2));
    let mut phases = Vec::new();
    for on in [false, true, false, true] {
        live.config(if on { r#"{"agents":"on","update_check":"off"}"# } else { r#"{"agents":"on","update_check":"off","checkpoints":"off"}"# });
        std::thread::sleep(Duration::from_secs(1));
        let (rss0, cpu0) = (rss_mb(pid), cpu_s(pid));
        let mut waits: Vec<f64> = (0..100).map(|i| sent(&format!("plot(rnorm(1000), main = '{i}')"))).collect();
        std::thread::sleep(Duration::from_secs(1));
        let (m, _, p90) = stats(&mut waits);
        let (p99, max) = tail(&waits);
        phases.push((on, rss0, rss_mb(pid), cpu_s(pid) - cpu0, m, p90, p99, max));
    }
    let (dir, _) = live.checkpoint("r");
    let watcher: i64 = std::fs::read_to_string(live.dir.join(format!("state/corral/sessions/{sid}/keep-plots.pid"))).unwrap().trim().parse().unwrap();
    let watchers = std::fs::read_dir("/proc").unwrap().flatten()
        .filter_map(|e| std::fs::read(e.path().join("cmdline")).ok())
        .filter(|c| String::from_utf8_lossy(c).contains("_keep-plots") && String::from_utf8_lossy(c).contains(&sid)).count();
    let pss = std::fs::read_to_string(format!("/proc/{watcher}/smaps_rollup")).unwrap_or_default().lines()
        .find(|l| l.starts_with("Pss:")).and_then(|l| l.split_whitespace().nth(1)?.parse::<f64>().ok()).unwrap_or(0.0) / 1024.0;
    let cpu0 = cpu_s(watcher);
    std::thread::sleep(Duration::from_secs(30));
    let rest = cpu_s(watcher) - cpu0;
    // From a command that draws to its PNG in the checkpoint.
    let mut reach = Vec::new();
    for i in 0..10 {
        let pngs = || std::fs::read_dir(dir.join("plots")).unwrap().flatten().filter(|f| f.path().extension().is_some_and(|e| e == "png")).map(|f| f.file_name()).collect::<Vec<_>>();
        let before = pngs();
        let start = Instant::now();
        let _ = live.send(&["--lang", "r", &format!("plot(rnorm(1000), main = 'reach {i}')")]);
        wait_for(Duration::from_secs(10), "the new PNG", || pngs().iter().any(|f| !before.contains(f)));
        reach.push(start.elapsed().as_secs_f64() * 1000.0);
        std::thread::sleep(Duration::from_millis(300));
    }
    let (reach_m, _, reach_p90) = stats(&mut reach);
    // A plot too heavy to keep (a 93 MB SVG) is left out, and remembered as such.
    sent("plot(runif(1e6), runif(1e6), pch = 16)");
    wait_for(Duration::from_secs(20), "the heavy plot left out", || {
        std::fs::read_to_string(dir.join("plots/skipped")).is_ok_and(|s| !s.trim().is_empty())
    });
    let count = |ext: &str| std::fs::read_dir(dir.join("plots")).unwrap().flatten().filter(|f| f.path().extension().is_some_and(|e| e == ext)).count();
    let (svg, png) = (count("svg"), count("png"));
    let plots_mb = folder_mb(&dir.join("plots"));

    println!("\nR plots, 100 commands that draw in each phase:");
    for (on, rss0, rss1, cpu, m, p90, p99, max) in &phases {
        println!("    checkpoints {:<3}  R {rss0:.0} -> {rss1:.0} MB, CPU {cpu:.2} s  wait median {m:.2} ms, p90 {p90:.2} ms, p99 {p99:.2} ms, max {max:.2} ms",
                 if *on { "on" } else { "off" });
    }
    println!("    watchers for this session {watchers}; at rest {pss:.1} MB (PSS), CPU {rest:.3} s in 30 s");
    println!("    from the command to its PNG in the checkpoint: median {reach_m:.0} ms, p90 {reach_p90:.0} ms");
    println!("    in the checkpoint: {svg} SVG and {png} PNG, {plots_mb:.1} MB");

    let (off, on) = (phases[2], phases[3]);
    assert!(on.4 - off.4 < 1.0, "a command that draws waited {:.2} ms more", on.4 - off.4);
    assert_eq!(watchers, 1, "one watcher per session");
    assert!(rest < 0.1, "the watcher used {rest:.2} s of CPU at rest");
    assert_eq!(png, 29, "the newest 30 plots but the heavy one, left out");
    assert!((on.2 - on.1) <= (off.2 - off.1) + 50.0, "R's memory grew more with checkpoints on");
}

/// How long a crashed R takes to come back with its objects, for two sizes.
#[test]
#[ignore]
fn restore_time_report() {
    for (size, load) in [("250 MB", "a <- data.frame(id = seq_len(1e7), x = rnorm(1e7), g = sample(letters, 1e7, TRUE))"),
                         ("1 GB", "a <- data.frame(id = seq_len(4e7), x = rnorm(4e7), y = runif(4e7))")] {
        let live = Live::start("restore");
        assert_eq!(live.eval(&[&format!("{load}; n <- nrow(a)")]).0, 0);
        live.wait_checkpoint("r", &["a", "n"]);
        std::thread::sleep(Duration::from_secs(6));
        let old = live.kernel_pid();
        let killed = Instant::now();
        Command::new("kill").args(["-9", &old.to_string()]).status().unwrap();
        wait_for(Duration::from_secs(120), "R with its objects", || {
            live.session("r").is_some_and(|(p, _)| p != old) && live.eval(&[r#"cat(exists("a") && nrow(a) == n)"#]).1.contains("TRUE")
        });
        let (dir, _) = live.checkpoint("r");
        let _ = dir;
        println!("\n{size} of objects: back {:.1} s after the crash", killed.elapsed().as_secs_f64());
    }
}


/// An agent's shell (no terminal) can't loosen the harness on its own: the user
/// decides in a popup, and the audit log keeps the request. Tightening never asks.
#[test]
#[ignore]
fn an_agent_cannot_loosen_the_harness_by_itself() {
    let live = Live::start("loosen");
    live.link_plugin();
    let config = live.dir.join("config/corral/config.json");
    live.config(r#"{"agents":"ask","agent_output":"structure"}"#);
    let agent = |args: &[&str]| -> (i32, String) {
        let out = live.command("corral").args(args).stdin(Stdio::null()).output().unwrap();
        (out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr))
    };

    let (code, text, request) = std::thread::scope(|s| {
        let asking = s.spawn(|| agent(&["config", "agents", "on"]));
        let request = live.answer_popup(&[], "refuse");
        let (code, text) = asking.join().unwrap();
        (code, text, request)
    });
    assert!(request.contains(r#""key":"agents""#) && request.contains(r#""to":"on""#), "{request}");
    assert_ne!(code, 0, "{text}");
    assert!(text.contains("refused"), "{text}");
    let settings = || std::fs::read_to_string(&config).unwrap().split_whitespace().collect::<String>();
    assert!(settings().contains(r#""agents":"ask""#));

    let (code, text) = std::thread::scope(|s| {
        let asking = s.spawn(|| agent(&["config", "agent_output", "full"]));
        live.answer_popup(&[], "allow");
        asking.join().unwrap()
    });
    assert_eq!(code, 0, "{text}");
    assert!(settings().contains(r#""agent_output":"full""#));

    // Without the approval notice a request waits unseen: turning it off asks too.
    let (code, text, request) = std::thread::scope(|s| {
        let asking = s.spawn(|| agent(&["config", "approval_notice", "off"]));
        let request = live.answer_popup(&[], "refuse");
        let (code, text) = asking.join().unwrap();
        (code, text, request)
    });
    assert!(request.contains(r#""key":"approval_notice""#) && request.contains(r#""from":"on""#) && request.contains(r#""to":"off""#), "{request}");
    assert_ne!(code, 0, "{text}");
    assert!(!settings().contains(r#""approval_notice":"off""#));

    let started = Instant::now();
    let (code, text) = agent(&["config", "agents", "off"]);
    assert_eq!(code, 0, "{text}");
    let (code, text) = agent(&["config", "approval_notice", "on"]);
    assert_eq!(code, 0, "{text}");
    assert!(started.elapsed() < Duration::from_secs(3), "tightening asked");

    let audit = std::fs::read_to_string(live.dir.join("state/corral/audit.jsonl")).unwrap();
    assert!(audit.contains(r#""decision":"refused""#) && audit.contains("corral config agents on"), "{audit}");
    assert!(audit.contains(r#""decision":"allowed""#) && audit.contains("corral config agent_output full"), "{audit}");
    assert!(audit.contains("corral config approval_notice off"), "{audit}");
}

/// Enter on a plot object in the variables pane with no Mirador page open: the window opens
/// while R draws, not after (a new window takes about as long as a drawing), with where
/// Corral will place it in its address, and only one, though R's first plot asks too.
#[test]
#[ignore]
fn a_plot_object_opens_mirador_while_r_draws() {
    // The "browser" writes down each address it is asked to open. Asked for an app window
    // (--app), it gets a window of Mirador's own, the kind Corral places.
    let script = PathBuf::from(format!("/tmp/corral-opens-{}.sh", std::process::id()));
    let log = script.with_extension("log");
    let _ = std::fs::remove_file(&log);
    std::fs::write(&script, format!("#!/bin/sh\necho \"$1\" >> '{}'\n", log.display())).unwrap();
    let browser = format!("sh {} --app={{url}}", script.display());
    let live = Live::start_with("drawopen", &[("CORRAL_BROWSER", browser.as_str())]);
    // R draws this one only once the test says so.
    let go = live.dir.join("go");
    let (code, text) = live.eval(&[&format!(r#"p_wait <- structure(list(), class = "waitplot"); print.waitplot <- function(x, ...) {{ while (!file.exists("{}")) Sys.sleep(0.05); plot(1:10) }}; cat("ok\n")"#, go.display())]);
    assert_eq!(code, 0, "{text}");
    let dir = live.session_dir("r").unwrap();
    let sid = dir.file_name().unwrap().to_string_lossy().to_string();
    let show = live.command("corral").args(["_show-object", dir.to_str().unwrap(), "p_wait"])
        .stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let opened = || std::fs::read_to_string(&log).unwrap_or_default();
    wait_for(Duration::from_secs(15), "Mirador's window, while R hasn't drawn", || !opened().is_empty());
    assert!(!dir.join("plots-url").exists(), "R had drawn already");
    // The browser gets a private page that sends it on to the address (from WSL, by
    // Windows' path to it), so the address, with the token, is read from the page.
    assert!(opened().contains("--app=file://") && !opened().contains("token="), "{}", opened());
    let page = std::fs::read_dir(live.dir.join("state/corral/open")).unwrap().flatten().map(|e| e.path())
        .find(|p| p.extension().is_some_and(|x| x == "html")).expect("no page in state/corral/open");
    let page = std::fs::read_to_string(page).unwrap();
    assert!(page.contains(&format!("#plot:{sid}::fit=")), "{page}");
    std::fs::write(&go, "").unwrap();
    let out = show.wait_with_output().unwrap();
    assert!(String::from_utf8_lossy(&out.stdout).contains("drawn and opened in Mirador"), "{}{}",
            String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    // R's first plot asks for the window too (`_plot-ready`): it finds the one open.
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(opened().lines().count(), 1, "windows opened: {}", opened());
    let _ = std::fs::remove_file(&script);
    let _ = std::fs::remove_file(&log);
}

/// strace's options for following connections, the programs started and the waits for a
/// signal: every child (-f), with the filter in the
/// kernel so the processes followed don't slow down (--seccomp-bpf), into the file after -o.
const STRACE: &[&str] = &["-f", "--seccomp-bpf", "-qq", "-e", "trace=execve,connect,sendto,sendmsg,rt_sigsuspend", "-o"];

/// The lines of a strace log that reach beyond the machine: an IPv4 or IPv6 address other
/// than loopback, and any DNS query (port 53), a resolver on the machine included, since it
/// passes the name on from outside the trace. Unix, netlink and unspecified sockets stay on
/// it. Each line comes with the program its process ran (its last execve before it), so a
/// failure says who.
fn beyond_the_machine(log: &str) -> Vec<String> {
    let mut program: std::collections::HashMap<&str, String> = std::collections::HashMap::new();
    let mut out = Vec::new();
    for l in log.lines() {
        let pid = l.split_whitespace().next().unwrap_or("");
        if l.contains("execve(\"") && !l.contains("= -1") {
            if let Some(args) = l.split_once(", [").map(|(_, a)| a.split("], ").next().unwrap_or("")) {
                program.insert(pid, args.chars().take(160).collect());
            }
            continue;
        }
        let beyond = if (l.contains("sa_family=AF_INET,") || l.contains("sa_family=AF_INET6")) && l.contains("_port=htons(53)") {
            true
        } else if l.contains("sa_family=AF_INET6") {
            !(l.contains("\"::1\"") || l.contains("\"::ffff:127."))
        } else if l.contains("sa_family=AF_INET,") {
            !l.contains("inet_addr(\"127.")
        } else {
            false
        };
        if beyond {
            out.push(format!("{l}\n    from {}", program.get(pid).map(String::as_str).unwrap_or("(a thread of an earlier process)")));
        }
    }
    out
}

/// While you work, nothing leaves the machine. A console, `corral eval`, a plot (httpgd,
/// the plots' checkpoint and Mirador), the table viewer's DuckDB, SQL, the variables and
/// the context, with every process herdr starts and each corral command run here followed
/// by strace: only 127.0.0.1, ::1, Unix and netlink sockets are reached. The daily version
/// check is off, as in every test (the security page lists it with the rest of Corral's
/// connections). Skipped without strace.
#[test]
#[ignore]
fn ordinary_work_stays_on_the_machine() {
    if Command::new("strace").arg("-V").output().is_err() {
        eprintln!("strace isn't installed: skipped");
        return;
    }
    // The check sees a connection when there is one: a deliberate one, to TEST-NET-1.
    let probe = std::env::temp_dir().join(format!("corral-strace-probe-{}", std::process::id()));
    let _ = Command::new("strace").args(STRACE).arg(&probe).args(["timeout", "2", "bash", "-c", "exec 3<>/dev/tcp/192.0.2.1/80"])
        .stdout(Stdio::null()).stderr(Stdio::null()).status();
    let caught = beyond_the_machine(&std::fs::read_to_string(&probe).unwrap_or_default());
    let _ = std::fs::remove_file(&probe);
    assert!(caught.iter().any(|l| l.contains("192.0.2.1")), "strace didn't see a deliberate connection: {caught:?}");

    let live = Live::start_traced("offline", &[("CORRAL_BROWSER", "print")]);
    let table = live.dir.join("x.parquet");
    // strace follows every child (-f) and ends when the last one does: a server a step
    // started would keep it waiting for good, so each step has a time limit.
    let traced = |n: usize, args: &[&str]| {
        let out = live.command("timeout").arg("120").arg("strace").args(STRACE).arg(live.dir.join(format!("strace-{n}.log"))).arg("corral").args(args)
            .stdin(Stdio::null()).output().unwrap();
        assert!(out.status.success(), "corral {args:?}: {}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    };
    traced(1, &["eval", "x <- data.frame(a = 1:1000, b = sin(1:1000)); summary(x)"]);
    traced(2, &["eval", "plot(x$a, x$b)"]);
    // The plot starts Mirador on its own (R runs `corral mirador` without waiting), a moment
    // after eval returns, under herdr's strace. Wait for it, so the next step finds it running
    // instead of starting another one under its own strace.
    let info = live.dir.join("state/corral/mirador.json");
    let answers = || field(&std::fs::read_to_string(&info).unwrap_or_default(), "port").and_then(|p| p.parse::<u16>().ok())
        .is_some_and(|p| std::net::TcpStream::connect(("127.0.0.1", p)).is_ok());
    let end = Instant::now() + Duration::from_secs(20);
    while !answers() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(answers(), "the plot didn't start Mirador within 20 s");
    traced(3, &["mirador", "--url"]);
    traced(4, &["eval", &format!("nanoparquet::write_parquet(x, \"{}\")", table.display())]);
    traced(5, &["_table", "--bench", table.to_str().unwrap(), "b"]);
    traced(6, &["eval", "--lang", "sql", "SELECT count(*) AS n, round(avg(b), 3) AS b FROM x"]);
    traced(7, &["vars", "--json"]);
    traced(8, &["context", "--json"]);
    // The plot watcher copies the plot into the checkpoint, and Mirador reads it: let them.
    std::thread::sleep(Duration::from_secs(3));
    let mut logs: Vec<PathBuf> = std::fs::read_dir(&live.dir).unwrap().flatten().map(|e| e.path())
        .filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("strace-"))).collect();
    logs.sort();
    assert_eq!(logs.len(), 10, "herdr's, the setup's and the eight above: {logs:?}");
    let seen: usize = logs.iter().map(|p| std::fs::read_to_string(p).unwrap_or_default().lines().filter(|l| !l.contains("execve(")).count()).sum();
    let beyond: Vec<String> = logs.iter().flat_map(|p| beyond_the_machine(&std::fs::read_to_string(p).unwrap_or_default())).collect();
    assert!(seen > 0, "strace logged nothing at all");
    assert!(beyond.is_empty(), "connections beyond the machine:\n{}", beyond.join("\n"));
    println!("{seen} connections followed, all on the machine");
}

/// R starts Corral's programs (the plot watcher, a plot's viewer, a table, a link) without
/// waiting for a signal. Its own system2(wait = FALSE) waits in sigsuspend() since R 4.4,
/// and hung the console for good when another of Ark's threads took the SIGCHLD it waited
/// for. strace sees that wait whether or not the signal is lost. Skipped without strace.
#[test]
#[ignore]
fn r_starts_programs_without_waiting_for_a_signal() {
    if Command::new("strace").arg("-V").output().is_err() {
        eprintln!("strace isn't installed: skipped");
        return;
    }
    let live = Live::start_traced("sigchld", &[("CORRAL_BROWSER", "print")]);
    let r = live.kernel_pid().to_string();
    let log = || std::fs::read_to_string(live.dir.join("strace-herdr.log")).unwrap_or_default();
    let waits = || log().lines().filter(|l| l.split_whitespace().next() == Some(r.as_str()) && l.contains("rt_sigsuspend(")).count();
    let before = waits();
    for (code, programs) in [("plot(1:3)", &["_keep-plots", "_plot-ready"][..]),
                             ("corral_view(mtcars, mirador = TRUE)", &["view"]),
                             ("browseURL('http://127.0.0.1:9/')", &["open"])] {
        let (status, out) = live.eval(&["--timeout", "30", code]);
        assert_eq!(status, 0, "{code}: {out}");
        for p in programs {
            wait_for(Duration::from_secs(10), p, || log().lines().any(|l| l.contains("execve(") && l.contains(&format!(", \"{p}\""))));
        }
    }
    assert_eq!(waits(), before, "R waited for a signal");
    // The check sees that wait when there is one: R's own, for a shell that lasts 0.2 s, so R
    // is waiting before it ends. Last, and with a time limit: this is the call that can hang.
    live.eval(&["--timeout", "5", "system('sleep 0.2; true', wait = FALSE)"]);
    assert!(waits() > before, "strace didn't see R's own wait");
}

/// With the sensitive profile, opening the workspace doesn't ask GitHub for a newer Corral,
/// though the daily check is on and due: the check never runs (it would note when it did),
/// and under strace nothing leaves the machine.
#[test]
#[ignore]
fn the_sensitive_profile_skips_the_version_check() {
    if Command::new("strace").arg("-V").output().is_err() {
        eprintln!("strace isn't installed: skipped");
        return;
    }
    let live = Live::start_traced("offlinecheck", &[("CORRAL_BROWSER", "print")]);
    live.config(r#"{"agents":"ask","agent_output":"structure","update_check":"on"}"#);
    let state = live.dir.join("state/corral/update-check.json");
    let _ = std::fs::remove_file(&state);
    let log = live.dir.join("strace-layout.log");
    let out = live.command("strace").args(STRACE).arg(&log).args(["corral", "layout", "--editor", ""])
        .stdin(Stdio::null()).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    // The check runs in the background, when it runs.
    std::thread::sleep(Duration::from_secs(2));
    assert!(!state.exists(), "the version check ran: {}", std::fs::read_to_string(&state).unwrap_or_default());
    let beyond = beyond_the_machine(&std::fs::read_to_string(&log).unwrap_or_default());
    assert!(beyond.is_empty(), "connections beyond the machine:\n{}", beyond.join("\n"));
}

/// A palette entry that is a key of a pane, not an action, says what Enter does with it
/// when it is selected: presses it there, or opens the window where it works; an action
/// still says Enter runs it.
#[test]
#[ignore]
fn the_palette_says_where_a_pane_key_works() {
    let live = Live::start("palettewhere");
    // Corral's editor keys, as an install leaves them: the editor's actions come from there.
    std::fs::create_dir_all(live.dir.join("config/fresh")).unwrap();
    std::fs::copy(concat!(env!("CARGO_MANIFEST_DIR"), "/../fresh/config.json"), live.dir.join("config/fresh/config.json")).unwrap();
    let split = live.run("herdr", &["pane", "split", &live.console, "--direction", "down"]);
    let pane = field(&split, "pane_id").unwrap_or_else(|| panic!("no pane in {split}"));
    live.run("herdr", &["pane", "run", &pane, "corral _keys"]);
    live.wait_screen(&pane, &["Search for a shortcut"]);
    live.run("herdr", &["pane", "send-text", &pane, "table: open it in mirador"]);
    // The start of the line at the bottom: a narrow pane cuts the rest.
    live.wait_screen(&pane, &["m works in the table viewer"]);
    for _ in 0.."table: open it in mirador".len() {
        live.run("herdr", &["pane", "send-keys", &pane, "backspace"]);
    }
    live.run("herdr", &["pane", "send-text", &pane, "mirador: open it in the browser"]);
    live.wait_screen(&pane, &["Enter run"]);
    for _ in 0.."mirador: open it in the browser".len() {
        live.run("herdr", &["pane", "send-keys", &pane, "backspace"]);
    }
    // An editor action you can change with Tab: Enter presses its key in the editor.
    live.run("herdr", &["pane", "send-text", &pane, "editor: run the line"]);
    live.wait_screen(&pane, &["Enter presses ctrl+r in the script"]);
}

/// lazygit, when you installed it (here a stand-in that writes where it ran), opens from the
/// palette's action in a popup, in the folder of the pane you are in: after a `cd` there,
/// that folder, not where the pane started. Without it, the palette doesn't list it.
#[test]
#[ignore]
fn lazygit_opens_in_the_folder_of_the_pane_you_are_in() {
    let live = Live::start("lazygit");
    let ran = live.dir.join("lazygit-ran");
    let lazygit = live.dir.join("bin/lazygit");
    std::fs::write(&lazygit, format!("#!/bin/sh\npwd > {}\n", ran.display())).unwrap();
    std::fs::set_permissions(&lazygit, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let sub = live.dir.join("proj/sub");
    std::fs::create_dir_all(&sub).unwrap();
    // A shell of yours, with the focus, that went into sub after it started.
    let split = live.run("herdr", &["pane", "split", &live.agent, "--direction", "down", "--focus"]);
    let pane = field(&split, "pane_id").unwrap_or_else(|| panic!("no pane in {split}"));
    live.run("herdr", &["pane", "run", &pane, "cd sub"]);
    wait_for(Duration::from_secs(10), "herdr to see the cd", || live.run("herdr", &["pane", "get", &pane]).contains("/proj/sub\""));
    live.link_plugin();
    let palette = live.run("corral", &["keys", "--list"]);
    assert!(palette.contains("Git: lazygit, in the folder of the pane you are in"), "{palette}");
    live.run("herdr", &["plugin", "action", "invoke", "lazygit", "--plugin", "corral"]);
    wait_for(Duration::from_secs(20), "lazygit's popup", || ran.exists());
    let folder = std::fs::read_to_string(&ran).unwrap();
    assert_eq!(folder.trim(), sub.display().to_string(), "{}", live.run("herdr", &["pane", "get", &pane]));
    assert!(live.problems().is_empty(), "{:?}", live.problems());
    // Not installed (not where this test looks, nor in /usr/bin): not in the palette.
    std::fs::remove_file(&lazygit).unwrap();
    if !Path::new("/usr/bin/lazygit").exists() {
        let out = live.command("corral").env("PATH", format!("{}:/usr/bin:/bin", live.dir.join("bin").display()))
            .args(["keys", "--list"]).output().unwrap();
        let palette = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success() && !palette.contains("lazygit"), "{palette}");
    }
}

/// Fresh in a pane of its own below the console, the whole width, with Corral's
/// configuration and plugin as an install leaves them, showing `file` from the project.
fn editor_pane(live: &Live, file: &str) -> String {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    std::fs::create_dir_all(live.dir.join("config/fresh/plugins")).unwrap();
    std::fs::copy(repo.join("fresh/config.json"), live.dir.join("config/fresh/config.json")).unwrap();
    std::fs::copy(repo.join("fresh/plugins/corral.ts"), live.dir.join("config/fresh/plugins/corral.ts")).unwrap();
    let run = live.dir.join("run");
    std::fs::create_dir_all(&run).unwrap();
    std::fs::set_permissions(&run, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    let split = live.run("herdr", &["pane", "split", &live.console, "--direction", "down"]);
    let script = field(&split, "pane_id").unwrap_or_else(|| panic!("no pane in {split}"));
    live.run("herdr", &["pane", "rename", &script, "corral:script"]);
    live.run("herdr", &["pane", "run", &script,
        &format!("XDG_RUNTIME_DIR={} {} --no-restore --locale en {file}", run.display(), fresh_under_test())]);
    script
}

/// A left click on the pane's screen, 1-based, as the terminal reports it (SGR): pressed and released.
fn click(live: &Live, pane: &str, col: usize, row: usize) {
    live.run("herdr", &["pane", "send-text", pane, &format!("\x1b[<0;{col};{row}M\x1b[<0;{col};{row}m")]);
}

/// Where `text` shows on the pane's screen, 1-based, its `nth` time from the top, plus `dx` cells.
fn on_screen(screen: &str, text: &str, nth: usize, dx: usize) -> (usize, usize) {
    screen.lines().enumerate()
        .filter_map(|(y, l)| l.find(text).map(|x| (l[..x].chars().count() + 1 + dx, y + 1)))
        .nth(nth)
        .unwrap_or_else(|| panic!("{text:?} isn't on the screen ({nth}):\n{screen}"))
}

/// The buttons in the script editor's status bar do what their keys do: a click on ▷,
/// where herdr draws it, sends the line under the cursor to the console. A script has no
/// chunk buttons.
#[test]
#[ignore]
fn a_click_on_the_editors_run_button_runs_the_line() {
    let live = Live::start_full("editorbuttons", &[], |proj| {
        std::fs::write(proj.join("draft.R"), "answer <- 41 + 1\n").unwrap();
    });
    let script = editor_pane(&live, "draft.R");
    // In a pane this narrow the status bar keeps ▷ and ▷▷; ≡ Corral needs more room.
    live.wait_screen(&script, &["answer <- 41 + 1", "▷▷"]);
    let screen = live.screen(&script);
    assert!(!screen.contains("Run Cell"), "{screen}");
    // The status bar is the pane's last row; ▷ is its first button.
    let bar = screen.lines().count() - 1;
    let (col, row) = on_screen(&screen, "▷", 0, 0);
    assert_eq!(row, bar + 1, "▷ isn't in the status bar:\n{screen}");
    assert!(live.eval(&["cat(exists('answer'))"]).1.contains("FALSE"), "nothing ran the line before the click");
    click(&live, &script, col, row);
    wait_for(Duration::from_secs(30), "answer, from the line the button sent", || live.eval(&["cat(exists('answer') && answer == 42)"]).1.contains("TRUE"));
}

/// In a document, each chunk's opening line has "▷ Run Cell │ Run Above", as VS Code
/// shows them: Run Above runs the chunks above it, Run Cell that chunk. A chunk Corral's
/// consoles don't run ({dot}) has none.
#[test]
#[ignore]
fn a_click_on_run_cell_or_run_above_runs_those_chunks() {
    let live = Live::start_full("chunkbuttons", &[], |proj| {
        std::fs::write(proj.join("report.qmd"), concat!(
            // Short, for the test's small pane; accents before the chunks, which Fresh counts in bytes.
            "Canción, año.\n```{r}\nfirst <- 1\n```\n",
            "```{r}\nsecond <- first + 1\n```\n",
            "```{dot}\ndigraph { a -> b }\n```\n",
        )).unwrap();
    });
    let script = editor_pane(&live, "report.qmd");
    live.wait_screen(&script, &["second <- first + 1", "Run Above"]);
    let screen = live.screen(&script);
    assert_eq!(screen.matches("Run Cell").count(), 2, "one for each chunk in R:\n{screen}");
    let r = |code: &str| live.eval(&[code]).1;
    // Run Above on the second chunk: the first one runs, not the second.
    let (col, row) = on_screen(&screen, "Run Above", 1, 2);
    click(&live, &script, col, row);
    wait_for(Duration::from_secs(30), "first, from the chunk above", || r("cat(exists('first'))").contains("TRUE"));
    assert!(r("cat(exists('second'))").contains("FALSE"), "Run Above ran its own chunk too");
    // Run Cell on the second chunk: that one.
    let (col, row) = on_screen(&live.screen(&script), "Run Cell", 1, 2);
    click(&live, &script, col, row);
    wait_for(Duration::from_secs(30), "second, from its chunk", || r("cat(exists('second') && second == 2)").contains("TRUE"));
}

/// Enter on a key the palette describes presses it in its pane, with the focus there:
/// "Editor: run the whole file" presses F5 in the script editor, which sends the file to
/// the console, as if you had pressed F5 yourself.
#[test]
#[ignore]
fn enter_in_the_palette_presses_the_key_in_its_pane() {
    let live = Live::start_full("paletteenter", &[], |proj| {
        std::fs::write(proj.join("draft.R"), "answer <- 41 + 1\n").unwrap();
    });
    // Corral's editor configuration and plugin, as an install leaves them.
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    std::fs::create_dir_all(live.dir.join("config/fresh/plugins")).unwrap();
    std::fs::copy(repo.join("fresh/config.json"), live.dir.join("config/fresh/config.json")).unwrap();
    std::fs::copy(repo.join("fresh/plugins/corral.ts"), live.dir.join("config/fresh/plugins/corral.ts")).unwrap();
    let run = live.dir.join("run");
    std::fs::create_dir_all(&run).unwrap();
    std::fs::set_permissions(&run, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    // The editor next to the console, labeled as the layout labels it.
    let split = live.run("herdr", &["pane", "split", &live.console, "--direction", "right"]);
    let script = field(&split, "pane_id").unwrap_or_else(|| panic!("no pane in {split}"));
    live.run("herdr", &["pane", "rename", &script, "corral:script"]);
    live.run("herdr", &["pane", "run", &script,
        &format!("XDG_RUNTIME_DIR={} {} --no-restore --locale en draft.R", run.display(), fresh_under_test())]);
    live.wait_screen(&script, &["answer <- 41 + 1"]);
    // The palette, inline in a pane of its own: the popup herdr opens takes no typing here.
    let split = live.run("herdr", &["pane", "split", &live.console, "--direction", "down"]);
    let palette = field(&split, "pane_id").unwrap_or_else(|| panic!("no pane in {split}"));
    live.run("herdr", &["pane", "run", &palette, "corral _keys"]);
    // Half a pane wide, the count of shortcuts covers part of the search line.
    live.wait_screen(&palette, &["shortcuts"]);
    live.run("herdr", &["pane", "send-text", &palette, "editor: run the whole file"]);
    live.wait_screen(&palette, &["Enter presses F5"]);
    live.run("herdr", &["pane", "send-keys", &palette, "enter"]);
    wait_for(Duration::from_secs(30), "answer, from the file F5 sent", || live.eval(&["cat(exists('answer') && answer == 42)"]).1.contains("TRUE"));
    // The focus went to the editor, where the key was pressed.
    let pane = live.run("herdr", &["pane", "get", &script]);
    assert!(pane.contains("\"focused\":true"), "the editor doesn't have the focus: {pane}");
}

/// The settings window, as herdr's: its tabs, each setting with the option in effect
/// ticked; Enter applies the one selected, as `corral config` does, and the tick moves.
/// Tab goes to the next tab. The palette lists only actions, and one for the window.
#[test]
#[ignore]
fn the_settings_window_applies_what_you_choose() {
    let live = Live::start("settings");
    live.config(r#"{"update_check":"off"}"#);
    // Inline in a pane of its own: the popup herdr opens takes no typing here.
    let split = live.run("herdr", &["pane", "split", &live.console, "--direction", "down"]);
    let pane = field(&split, "pane_id").unwrap_or_else(|| panic!("no pane in {split}"));
    live.run("herdr", &["pane", "run", &pane, "corral _settings audit"]);
    live.wait_screen(&pane, &["settings", "agents", "review", "Keep the audit log", "90 days (the default) ✓"]);
    // Enter on the one ticked saves it: the default, which nothing had saved.
    let config = || std::fs::read_to_string(live.dir.join("config/corral/config.json")).unwrap().replace(' ', "");
    assert!(!config().contains("audit_days"), "{}", config());
    for key in ["down", "enter"] {
        live.run("herdr", &["pane", "send-keys", &pane, key]);
    }
    let saved = (0..50).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(100));
        config().contains(r#""audit_days":"90""#)
    });
    assert!(saved, "{}", config());
    for key in ["up", "enter"] {
        live.run("herdr", &["pane", "send-keys", &pane, key]);
    }
    live.wait_screen(&pane, &["30 days ✓"]);
    let config = std::fs::read_to_string(live.dir.join("config/corral/config.json")).unwrap();
    assert!(config.replace(' ', "").contains(r#""audit_days":"30""#), "{config}");
    assert!(!live.screen(&pane).contains("90 days (the default) ✓"), "{}", live.screen(&pane));
    // Tab: the next tab, layout.
    live.run("herdr", &["pane", "send-keys", &pane, "tab"]);
    live.wait_screen(&pane, &["A new layout starts with", "Python"]);
    // The palette: no settings, one entry that opens them.
    let palette = live.run("corral", &["keys", "--json"]);
    assert!(palette.contains("herdr:settings") && !palette.contains("herdr:audit-30") && !palette.contains("herdr:agents-ask"), "{palette}");

    // The review tab: the reviewers installed, and Enter on one lists the models it offers
    // (a fake agy's, as agy 1.5 prints them, taking 2 s as it does: herdr sees an agent in a
    // pane while an `agy` runs there), kept for the next time; the one chosen is saved with
    // it, and another can be typed.
    let agy = live.dir.join("bin/agy");
    std::fs::create_dir_all(agy.parent().unwrap()).unwrap();
    std::fs::write(&agy, "#!/bin/sh\n[ \"$1\" = models ] || exit 1\necho 'Fetching available models...' >&2; sleep 2\n\
                          printf 'gemini-4-neon-high\\tGemini 4 Neon (High)\\ngemini-4-carbon-high\\tGemini 4 Carbon (High)\\n'\n").unwrap();
    std::fs::set_permissions(&agy, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    live.run("herdr", &["pane", "send-keys", &pane, "esc"]);
    // Closed, so what follows goes to the shell.
    let closed = (0..50).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(100));
        !live.screen(&pane).contains("A new layout starts with")
    });
    assert!(closed, "{}", live.screen(&pane));
    // With the fake agy first on the PATH (the pane's shell keeps its own).
    live.run("herdr", &["pane", "run", &pane, &format!("PATH={}:\"$PATH\" corral _settings review", agy.parent().unwrap().display())]);
    // Its heading scrolls off in this small pane; its notes stay above its options.
    live.wait_screen(&pane, &["Those installed here: Enter on one"]);
    // Claude Code first when it is installed here.
    if live.screen(&pane).contains("Claude Code (Anthropic's models)") {
        live.run("herdr", &["pane", "send-keys", &pane, "down"]);
    }
    live.wait_screen(&pane, &["▸ Antigravity (Google's models"]);
    live.run("herdr", &["pane", "send-keys", &pane, "enter"]);
    live.wait_screen(&pane, &["Antigravity: which model", "▸ the default, gemini-4-neon-high", "Gemini 4 Neon (High) · gemini-4-neon-high"]);
    for key in ["down", "down"] {
        live.run("herdr", &["pane", "send-keys", &pane, key]);
    }
    live.wait_screen(&pane, &["▸ Gemini 4 Carbon (High) · gemini-4-carbon-high"]);
    live.run("herdr", &["pane", "send-keys", &pane, "enter"]);
    // Back in the tab, Antigravity ticked (its model, clipped in this narrow pane, is in the settings).
    let ticked = |name: &str| live.screen(&pane).lines().any(|l| l.contains(name) && l.contains('✓'));
    assert!((0..50).any(|_| { std::thread::sleep(std::time::Duration::from_millis(100)); ticked("▸  Antigravity") }), "{}", live.screen(&pane));
    let config = || std::fs::read_to_string(live.dir.join("config/corral/config.json")).unwrap().replace(' ', "");
    assert!(config().contains(r#""review_agent":"agy""#) && config().contains(r#""review_model":"gemini-4-carbon-high""#), "{}", config());
    let kept = std::fs::read_to_string(live.dir.join("state/corral/review-models.json")).unwrap();
    assert!(kept.contains("gemini-4-carbon-high"), "{kept}");
    // Opened again, on the model in effect; another, typed on the line the last one opens.
    live.run("herdr", &["pane", "send-keys", &pane, "enter"]);
    live.wait_screen(&pane, &["▸ Gemini 4 Carbon"]);
    assert!(ticked("▸  Gemini 4 Carbon"), "{}", live.screen(&pane));
    live.run("herdr", &["pane", "send-keys", &pane, "down", "down", "enter"]);
    live.wait_screen(&pane, &["Model:"]);
    for key in ["m", "y", "-", "m", "o", "d", "e", "l", "enter"] {
        live.run("herdr", &["pane", "send-keys", &pane, key]);
    }
    let saved = (0..50).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(100));
        config().contains(r#""review_model":"my-model""#)
    });
    assert!(saved, "{}", config());
}

/// After an update the palette offers the version it replaced, read from the install
/// record, and herdr takes the plugin's action for it; without one there is no entry.
#[test]
#[ignore]
fn the_palette_offers_the_version_an_update_replaced() {
    let live = Live::start("previous");
    live.link_plugin();
    let actions = live.run("herdr", &["plugin", "action", "list"]);
    assert!(actions.contains("update-previous"), "{actions}");
    live.config(r#"{"update_check":"off"}"#);
    assert!(!live.run("corral", &["keys", "--json"]).contains("herdr:update-previous"), "nothing to go back to");
    // The record an update leaves: the running version, and the older one it replaced.
    std::fs::create_dir_all(live.dir.join("state/corral")).unwrap();
    let record = format!(r#"{{"version":"{}","updated_from":"0.3.8","in_place":false}}"#, env!("CARGO_PKG_VERSION"));
    std::fs::write(live.dir.join("state/corral/install.json"), record).unwrap();
    let json = live.run("corral", &["keys", "--json"]);
    assert!(json.contains("back to Corral 0.3.8"), "{json}");
}

/// The settings say what is in effect, with a real herdr and console: the global profile,
/// and the console's project by its folder's name, the one in effect there when it is
/// stricter. Its option acts on that same folder.
#[test]
#[ignore]
fn the_settings_say_what_is_in_effect() {
    let live = Live::start("palette");
    let proj = std::fs::canonicalize(live.dir.join("proj")).unwrap();
    let entry = |json: &str, id: &str| -> Option<String> {
        let at = json.find(&format!(r#""id": "setting:{id}""#))?;
        let start = json[..at].rfind('{')?;
        Some(json[start..at + json[at..].find('}')?].to_string())
    };
    live.config(r#"{"agents":"ask","agent_output":"full","update_check":"off"}"#);
    let json = live.run("corral", &["settings", "--json"]);
    let standard = entry(&json, "profile-standard").unwrap();
    assert!(standard.contains(r#""in_effect": "active""#), "{standard}");
    let project = entry(&json, "profile-project-sensitive").unwrap();
    assert!(project.contains("Project proj: sensitive in every session") && project.contains(r#""in_effect": false"#), "{project}");
    assert!(entry(&json, "profile-project-clear").is_none(), "nothing to remove: {json}");

    live.config(&format!(r#"{{"agents":"ask","agent_output":"full","update_check":"off","projects":{{"{}":"sensitive"}}}}"#, proj.display()));
    let json = live.run("corral", &["settings", "--json"]);
    // The console runs by the project's sensitive profile; standard stays the global one.
    for (id, state) in [("profile-project-sensitive", "active"), ("profile-sensitive", "active"), ("profile-standard", "global"),
                        ("output-structure", "active"), ("output-full", "global"), ("agents-ask", "active")] {
        let e = entry(&json, id).unwrap();
        assert!(e.contains(&format!(r#""in_effect": "{state}""#)), "{id}: {e}");
    }
    let clear = entry(&json, "profile-project-clear").unwrap();
    assert!(clear.contains("Project proj: remove its profile (back to standard)"), "{clear}");
    // From another workspace with no console of its own, this one's project isn't offered.
    let other_dir = live.dir.join("other");
    std::fs::create_dir_all(&other_dir).unwrap();
    let other = field(&live.run("herdr", &["workspace", "create", "--cwd", other_dir.to_str().unwrap()]), "workspace_id").expect("no workspace");
    let out = live.command("corral").env("HERDR_ENV", "1").env("HERDR_WORKSPACE_ID", &other).args(["settings", "--json"]).output().unwrap();
    let json = String::from_utf8_lossy(&out.stdout);
    assert!(entry(&json, "profile-project-sensitive").is_none(), "another workspace's project: {json}");
    assert!(entry(&json, "profile-standard").unwrap().contains(r#""in_effect": "active""#), "{json}");
    // The settings window runs `corral profile --project --clear`, as the user: that folder's
    // profile goes (from an agent, loosening it would wait for the user's approval).
    let out = live.command("corral").env("HERDR_PLUGIN_ID", "corral").args(["profile", "--project", "--clear"]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let config = std::fs::read_to_string(live.dir.join("config/corral/config.json")).unwrap();
    assert!(!config.contains(&proj.display().to_string()), "{config}");
}

/// Three ways round the harness, closed: an agent's `corral send` (it would type code
/// into the console with no approval, no output mode and no audit), `corral config
/// projects` (it would replace every project's profile, unasked) and, with agents off,
/// `corral vars --json` (the agent would still read names and previews). The editor's
/// keys send from a pane that isn't an agent's, and still work.
#[test]
#[ignore]
fn an_agent_cannot_go_around_the_harness() {
    let live = Live::start("around");
    let config = live.dir.join("config/corral/config.json");
    live.config(r#"{"agents":"on","agent_output":"full","update_check":"off","projects":{"/tmp/clinic":"sensitive"}}"#);
    // An agent: no terminal, and outside any pane herdr sees as a person's.
    let agent = |args: &[&str]| -> (i32, String) {
        let out = live.command("corral").args(args).stdin(Stdio::null()).output().unwrap();
        (out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr))
    };
    let (code, text) = agent(&["send", "--lang", "r", "--", "leaked <- 42"]);
    assert_eq!(code, 3, "{text}");
    assert!(text.contains("corral eval"), "{text}");
    // A pane herdr doesn't list can't be told apart from an agent's: refused too.
    let out = live.command("corral").env("HERDR_PANE_ID", "no-such-pane").args(["send", "--lang", "r", "--", "leaked <- 43"])
        .stdin(Stdio::null()).output().unwrap();
    assert_eq!(out.status.code(), Some(3), "{}", String::from_utf8_lossy(&out.stderr));
    // From the console's own pane, as the editor's keys do from theirs: it still sends.
    let out = live.command("corral").env("HERDR_PANE_ID", &live.console).args(["send", "--lang", "r", "--", "sent_by_keys <- 1"])
        .stdin(Stdio::null()).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    std::thread::sleep(Duration::from_millis(800));
    let (code, text) = live.eval(&[r#"cat("leaked:", exists("leaked"), "sent:", exists("sent_by_keys"), "\n")"#]);
    assert!(code == 0 && text.contains("leaked: FALSE sent: TRUE"), "{text}");
    let audit = std::fs::read_to_string(live.dir.join("state/corral/audit.jsonl")).unwrap();
    assert!(audit.contains(r#""decision":"refused""#) && audit.contains("corral send from an agent") && audit.contains("leaked <- 42"), "{audit}");

    let (code, text) = agent(&["config", "projects", "x"]);
    assert_ne!(code, 0, "{text}");
    assert!(text.contains("corral profile"), "{text}");
    let settings = std::fs::read_to_string(&config).unwrap().split_whitespace().collect::<String>();
    assert!(settings.contains(r#""projects":{"/tmp/clinic":"sensitive"}"#), "{settings}");

    let (code, text) = agent(&["config", "agents", "off"]);
    assert_eq!(code, 0, "{text}");
    let (code, text) = agent(&["vars", "--json"]);
    assert_eq!(code, 3, "{text}");
    assert!(text.contains("agents are off") && !text.contains(r#""vars""#), "{text}");
}

/// With restricted output, a request past its timeout doesn't tell the agent where
/// the full output is: that file holds the values it mustn't see.
#[test]
#[ignore]
fn restricted_output_never_points_to_the_values() {
    let live = Live::start("restricted");
    live.config(r#"{"agents":"on","agent_output":"structure"}"#);
    let secret = format!(r#"{}; cat("secret", 42, "\n")"#, live.hold("slow"));
    let (code, text) = live.eval(&["--timeout", "1", &secret]);
    assert_eq!(code, 2, "{text}");
    assert!(text.contains("still running"), "{text}");
    assert!(!text.contains(".out") && !text.contains("eval/"), "it pointed to the output: {text}");
    assert!(!text.contains("secret"), "{text}");
}

/// Code with control or invisible characters can't hide what it does: the approval
/// popup shows it written out (ESC as ␛) with a warning and wraps long lines, and
/// the R and Python consoles print it written out before echoing it.
#[test]
#[ignore]
fn hidden_characters_show_in_the_popup_and_the_console() {
    let live = Live::start("hidden");
    live.link_plugin();
    live.config(r#"{"agents":"ask"}"#);
    // It runs x <- 1, but a terminal draws y <- 2 over it; the second line is long.
    let long = format!("z <- c({}9999)", "1, ".repeat(60));
    let code = format!("x <- 1 # \x1b[1K\x1b[Gy <- 2\n{long}");
    let (status, text, popup) = std::thread::scope(|s| {
        let asking = s.spawn(|| live.eval(&[&code]));
        let request = live.wait_popup(&[]);
        // The popup as you'd see it, drawn in a pane of its own.
        let env = format!("CORRAL_REQUEST={}", request.display());
        let split = live.run("herdr", &["pane", "split", &live.console, "--direction", "down", "--env", &env]);
        let pane = field(&split, "pane_id").unwrap_or_else(|| panic!("no pane in {split}"));
        live.run("herdr", &["pane", "run", &pane, "corral _approve"]);
        let mut popup = String::new();
        wait_for(Duration::from_secs(15), "the popup", || {
            popup = live.screen(&pane);
            popup.contains("9999)") || popup.split_whitespace().collect::<String>().contains("9999)")
        });
        let decision = field(&std::fs::read_to_string(&request).unwrap(), "decision").unwrap();
        std::fs::write(decision, "run").unwrap();
        let (status, text) = asking.join().unwrap();
        (status, text, popup)
    });
    assert_eq!(status, 0, "{text}");
    assert!(popup.contains("control or invisible characters"), "no warning:\n{popup}");
    assert!(popup.contains("x <- 1 # ␛[1K␛[Gy <- 2"), "the line isn't written out:\n{popup}");
    let joined: String = popup.split_whitespace().collect();
    assert!(joined.contains(&long.split_whitespace().collect::<String>()), "the long line was cut:\n{popup}");

    live.wait_screen(&live.console, &["written out, it says:", "#   x <- 1 # ␛[1K␛[Gy <- 2"]);
    live.config(r#"{"agents":"on"}"#);
    let (_, text) = live.eval(&[r#"cat(exists("y"), x, length(z), "\n")"#]);
    assert!(text.contains("FALSE 1 61"), "{text}");

    // Python prints it written out too; plain code doesn't get the notice.
    let (status, text) = live.eval(&["--lang", "python", "a = 1 # \x1b[1K\x1bGb = 2"]);
    assert_eq!(status, 0, "{text}");
    let pane = live.session("python").expect("no Python session").1;
    live.wait_screen(&pane, &["#   a = 1 # ␛[1K␛Gb = 2"]);
    let (_, text) = live.eval(&["--lang", "python", "print('b' in globals(), a)"]);
    assert!(text.contains("False 1"), "{text}");
    assert!(!text.contains("written out"), "{text}");
}

/// A sensitive session stays sensitive after a crash: its objects come back into a
/// session that is marked too, so agents still need approval (here nobody can give
/// it, so nothing runs) and never get the values. R and Python.
#[test]
#[ignore]
fn sensitive_sessions_stay_sensitive_after_a_crash() {
    let live = Live::start("sensitive");
    assert_eq!(live.eval(&["secret <- 42"]).0, 0);
    live.wait_checkpoint("r", &["secret"]);
    // Marked after the checkpoint was written: the mark reaches it at once.
    assert_eq!(live.eval(&["corral_sensitive()"]).0, 0);
    std::thread::sleep(Duration::from_secs(5)); // older than 5 s: the console starts R again by itself
    let old = live.kernel_pid();
    Command::new("kill").args(["-9", &old.to_string()]).status().unwrap();
    wait_for(Duration::from_secs(60), "a new R session", || live.session("r").is_some_and(|(p, _)| p != old));
    let (status, text) = live.eval(&["cat(secret, \"\\n\")"]);
    assert_eq!(status, 3, "it ran without approval: {text}");
    assert!(!text.contains("42"), "{text}");
    live.wait_screen(&live.console, &["Back in", "marked sensitive"]);

    assert_eq!(live.eval(&["--lang", "python", "s = 42"]).0, 0);
    live.wait_checkpoint("python", &["s"]);
    assert_eq!(live.eval(&["--lang", "python", "corral_sensitive()"]).0, 0);
    let (pid, pane) = live.session("python").unwrap();
    crash(pid);
    let (status, text) = live.eval(&["--lang", "python", "print(s)"]);
    assert_eq!(status, 3, "it ran without approval: {text}\nscreen:\n{}", live.screen(&pane));
    assert!(!text.contains("42"), "{text}");
    live.wait_screen(&pane, &["Restored", "marked sensitive"]);
}

/// While a request waits in its popup, herdr's sidebar names the agent that asked as
/// needing you ("claude · needs you"), also for Claude Code, whose herdr integration keeps
/// its state to herdr; and its own name comes back once the request is answered, also
/// when the popup stopped without taking it back. With approval_notice off, only the popup.
#[test]
#[ignore]
fn herdr_names_the_agent_waiting_while_its_request_waits() {
    let live = Live::start("waiting");
    live.link_plugin();
    let split = live.run("herdr", &["pane", "split", &live.console, "--direction", "down"]);
    let agent = field(&split, "pane_id").unwrap_or_else(|| panic!("no pane in {split}"));
    // Claude Code as herdr sees it: a process named claude, with its session registered the
    // way herdr's Claude Code integration does.
    let claude = live.dir.join("agent/claude");
    std::fs::create_dir_all(claude.parent().unwrap()).unwrap();
    // A loop, not exec: the process keeps the name herdr recognizes.
    std::fs::write(&claude, "#!/bin/sh\nprintf 'ready\\n'\nwhile read -r line; do :; done\n").unwrap();
    std::fs::set_permissions(&claude, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    live.run("herdr", &["pane", "run", &agent, &claude.display().to_string()]);
    wait_for(Duration::from_secs(10), "herdr seeing claude in the pane",
             || field(&live.run("herdr", &["pane", "get", &agent]), "agent").as_deref() == Some("claude"));
    {
        use std::io::{BufRead, Write};
        let mut sock = std::os::unix::net::UnixStream::connect(live.dir.join("config/herdr/herdr.sock")).unwrap();
        let seq = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        writeln!(sock, r#"{{"id":"t","method":"pane.report_agent_session","params":{{"pane_id":"{agent}","source":"herdr:claude","agent":"claude","seq":{seq},"agent_session_id":"corral-test"}}}}"#).unwrap();
        let mut reply = String::new();
        std::io::BufReader::new(&sock).read_line(&mut reply).unwrap();
        assert!(reply.contains("\"ok\""), "herdr didn't take the session: {reply}");
    }
    // The name herdr's sidebar shows for the agent: Some(None) for its own, None when herdr
    // couldn't say. Never fails: it runs while eval waits for its answer, and a failure
    // there would leave the test waiting with it.
    let named = || live.command("herdr").args(["pane", "get", &agent]).output().ok()
        .filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .filter(|get| get.contains("\"pane_id\"")).map(|get| field(&get, "display_agent"));
    let waiting = || named() == Some(Some("claude · needs you".to_string()));
    let own_name = || named() == Some(None);
    let within = |limit: Duration, ready: &dyn Fn() -> bool| {
        let end = Instant::now() + limit;
        while !ready() {
            if Instant::now() >= end { return false; }
            std::thread::sleep(Duration::from_millis(200));
        }
        true
    };
    // A request from the agent's pane. `meanwhile` looks at herdr while the popup waits,
    // with the request's path; the popup is answered after it, and only then the test checks.
    let ask = |answer: &str, meanwhile: &dyn Fn(&Path) -> bool| {
        std::thread::scope(|s| {
            let asking = s.spawn(|| live.command("corral").env("HERDR_PANE_ID", &agent).args(["eval", "z <- 1"])
                .stdin(Stdio::null()).output().unwrap());
            let request = live.wait_popup(&[]);
            let seen = meanwhile(&request);
            live.answer_popup(&[], answer);
            (asking.join().unwrap(), seen)
        })
    };
    let shown = |_: &Path| within(Duration::from_secs(10), &waiting);
    let given_back = |what: &str| assert!(within(Duration::from_secs(10), &own_name), "{what}: the agent still named as waiting, or its name unread");
    live.config(r#"{"agents":"ask","update_check":"off"}"#);
    let (out, seen) = ask("run", &shown);
    assert!(seen, "herdr didn't name the agent as waiting while its request waited");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    given_back("run");
    let (out, seen) = ask("refuse", &shown);
    assert!(seen, "herdr didn't name the agent as waiting while its request waited");
    assert!(!out.status.success(), "a refused request ran");
    given_back("refuse");

    // The popup killed while it waits: it can't take the name back, and eval does once the
    // question ends.
    let (_, seen) = ask("refuse", &|request: &Path| {
        if !shown(request) { return false; }
        let name = request.file_name().unwrap().to_string_lossy().to_string();
        let popup: Vec<String> = std::fs::read_dir("/proc").into_iter().flatten().flatten()
            .filter(|e| std::fs::read(e.path().join("environ")).is_ok_and(|env| env.split(|b| *b == 0)
                .any(|v| v.starts_with(b"CORRAL_REQUEST=") && v.ends_with(name.as_bytes()))))
            .map(|e| e.file_name().to_string_lossy().to_string()).collect();
        if popup.is_empty() { return false; }
        let _ = Command::new("kill").arg("-9").args(&popup).status();
        std::thread::sleep(Duration::from_secs(1));
        waiting()
    });
    assert!(seen, "the agent wasn't left named as waiting after its popup was killed");
    given_back("a killed popup");

    live.config(r#"{"agents":"ask","update_check":"off","approval_notice":"off"}"#);
    let (_, left) = ask("refuse", &|_: &Path| { std::thread::sleep(Duration::from_secs(2)); own_name() });
    assert!(left, "with approval_notice off, herdr named the agent as waiting, or its name unread");
}

/// herdr's popup is modal for the whole session: a question from an agent in a workspace
/// you aren't looking at would cover the project in view. It waits for you there: the
/// sidebar names the agent as needing you and no popup opens until you go to its
/// workspace. With approval_notice off nothing would tell you, so it opens at once.
#[test]
#[ignore]
fn a_question_from_another_workspace_waits_until_you_go_there() {
    let live = Live::start("away");
    live.link_plugin();
    let split = live.run("herdr", &["pane", "split", &live.console, "--direction", "down"]);
    let agent = field(&split, "pane_id").unwrap_or_else(|| panic!("no pane in {split}"));
    // Claude Code as herdr sees it, as in herdr_names_the_agent_waiting_while_its_request_waits.
    let claude = live.dir.join("agent/claude");
    std::fs::create_dir_all(claude.parent().unwrap()).unwrap();
    std::fs::write(&claude, "#!/bin/sh\nprintf 'ready\\n'\nwhile read -r line; do :; done\n").unwrap();
    std::fs::set_permissions(&claude, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    live.run("herdr", &["pane", "run", &agent, &claude.display().to_string()]);
    wait_for(Duration::from_secs(10), "herdr seeing claude in the pane",
             || field(&live.run("herdr", &["pane", "get", &agent]), "agent").as_deref() == Some("claude"));
    let named = || live.command("herdr").args(["pane", "get", &agent]).output().ok()
        .filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .and_then(|get| field(&get, "display_agent"));
    // The popup for a request, by its process (the plugin's, with the request in its environment).
    let popup_up = |request: &Path| {
        let name = request.file_name().unwrap().to_string_lossy().to_string();
        std::fs::read_dir("/proc").into_iter().flatten().flatten().any(|e| std::fs::read(e.path().join("environ"))
            .is_ok_and(|env| env.split(|b| *b == 0).any(|v| v.starts_with(b"CORRAL_REQUEST=") && v.ends_with(name.as_bytes()))))
    };
    let in_view = |w: &str| live.run("herdr", &["workspace", "get", w]).contains(r#""focused":true"#);
    let created = live.run("herdr", &["workspace", "create", "--label", "other", "--focus"]);
    let other = field(&created, "workspace_id").unwrap_or_else(|| panic!("no workspace in {created}"));
    live.run("herdr", &["workspace", "focus", &other]);
    assert!(in_view(&other) && !in_view(&live.workspace), "the agent's workspace is still in view");
    let ask = |answer: &str, meanwhile: &dyn Fn(&Path)| {
        std::thread::scope(|s| {
            let asking = s.spawn(|| live.command("corral").env("HERDR_PANE_ID", &agent).args(["eval", "z <- 1"])
                .stdin(Stdio::null()).output().unwrap());
            let request = live.wait_popup(&[]);
            meanwhile(&request);
            live.answer_popup(&[], answer);
            asking.join().unwrap()
        })
    };

    live.config(r#"{"agents":"ask","update_check":"off"}"#);
    let out = ask("run", &|request: &Path| {
        wait_for(Duration::from_secs(10), "the agent named as needing you", || named().as_deref() == Some("claude · needs you"));
        std::thread::sleep(Duration::from_millis(1500));
        assert!(!popup_up(request), "the popup opened over another workspace");
        live.run("herdr", &["workspace", "focus", &live.workspace]);
        wait_for(Duration::from_secs(10), "the popup, once in the agent's workspace", || popup_up(request));
    });
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    wait_for(Duration::from_secs(10), "the agent's own name back", || named().is_none());

    // Without notices, at once, wherever you are.
    live.run("herdr", &["workspace", "focus", &other]);
    live.config(r#"{"agents":"ask","update_check":"off","approval_notice":"off"}"#);
    let out = ask("refuse", &|request: &Path| {
        wait_for(Duration::from_secs(10), "the popup with notices off", || popup_up(request));
    });
    assert!(!out.status.success(), "a refused request ran");
}

/// A request answered at once tells nothing outside its popup; one that waits gets a
/// notice on the desktop (notify-send here) after 3 seconds, not before, asking for the
/// desktop's sound.
#[test]
#[ignore]
fn a_request_that_waits_tells_the_desktop_after_3_seconds() {
    // macOS's notifications have no stand-in: none on the machine running the tests.
    if !cfg!(target_os = "linux") {
        return;
    }
    let live = Live::start("waitnotice");
    live.link_plugin();
    live.config(r#"{"agents":"ask","update_check":"off"}"#);
    let told = live.dir.join("told");
    let notifier = live.dir.join("bin/notify-send");
    std::fs::write(&notifier, format!("#!/bin/sh\nprintf '%s\\n' \"$@\" >> {}\n", told.display())).unwrap();
    std::fs::set_permissions(&notifier, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let notice = || std::fs::read_to_string(&told).unwrap_or_default();
    // A request, answered `after` it shows; when the notice came, if it did.
    let ask = |after: Duration| {
        std::thread::scope(|s| {
            let asking = s.spawn(|| live.command("corral").env("DISPLAY", ":99").env_remove("WAYLAND_DISPLAY")
                .args(["eval", "z <- 1"]).stdin(Stdio::null()).output().unwrap());
            live.wait_popup(&[]);
            let start = Instant::now();
            let mut came = None;
            while start.elapsed() < after {
                if came.is_none() && !notice().is_empty() {
                    came = Some(start.elapsed());
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            live.answer_popup(&[], "run");
            let out = asking.join().unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
            came
        })
    };

    // Answered at once: nothing, then or after.
    assert_eq!(ask(Duration::ZERO), None);
    std::thread::sleep(Duration::from_secs(4));
    assert!(notice().is_empty(), "a request answered at once still told the desktop: {}", notice());

    // Left waiting: told after 3 seconds (within 8, for a loaded machine), with the
    // desktop's sound and without the code.
    let came = ask(Duration::from_secs(8)).expect("no notice on the desktop within 8 seconds of the request");
    assert!(came >= Duration::from_millis(2500), "the notice came after {came:?}, before 3 seconds");
    let text = notice();
    assert!(text.contains("Corral: an agent is waiting for you") && text.contains("It wants to run code in your R console. Answer in herdr."), "{text}");
    assert!(text.contains("--hint=string:sound-name:message-new-instant"), "{text}");
    assert!(!text.contains("z <- 1"), "the notice showed the code: {text}");
}

/// An agent that runs its commands in a terminal of its own still can't loosen the
/// harness by itself: from a pane herdr sees an agent in, it asks, and so it does from a
/// Corral console's pane, where an agent's request runs. From your own terminal it doesn't.
#[test]
#[ignore]
fn an_agent_in_a_terminal_still_asks() {
    let live = Live::start("agentpty");
    live.link_plugin();
    live.config(r#"{"agents":"ask"}"#);
    let settings = || std::fs::read_to_string(live.dir.join("config/corral/config.json")).unwrap().split_whitespace().collect::<String>();
    let pane = |name: &str| {
        let split = live.run("herdr", &["pane", "split", &live.console, "--direction", "down"]);
        let pane = field(&split, "pane_id").unwrap_or_else(|| panic!("no pane in {split}"));
        live.run("herdr", &["pane", "rename", &pane, name]);
        pane
    };

    // A shell with a terminal, in a pane herdr sees Claude Code in.
    let agent = pane("agent");
    live.run("herdr", &["pane", "report-agent", "--source", "corral-test", "--agent", "claude", "--state", "working", &agent]);
    let seen = live.run("herdr", &["pane", "get", &agent]);
    assert!(seen.contains("claude"), "herdr doesn't see the agent: {seen}");
    live.run("herdr", &["pane", "run", &agent, "corral config agents on"]);
    let request = live.answer_popup(&[], "refuse");
    assert!(request.contains(r#""key":"agents""#) && request.contains(&format!(r#""agent_pane":"{agent}""#)), "{request}");
    wait_for(Duration::from_secs(10), "the refusal", || live.screen(&agent).contains("refused"));
    assert!(settings().contains(r#""agents":"ask""#), "{}", settings());

    // A shell with a terminal in a Corral console's pane: what runs there is the session's
    // code, an agent's request among it (Python's console has a terminal), so it asks too.
    let console = pane("corral:python");
    live.run("herdr", &["pane", "run", &console, "corral config agents on"]);
    let request = live.answer_popup(&[], "refuse");
    assert!(request.contains(r#""key":"agents""#), "{request}");
    wait_for(Duration::from_secs(10), "the refusal in the console's pane", || live.screen(&console).contains("refused"));
    assert!(settings().contains(r#""agents":"ask""#), "{}", settings());

    // The same in your own terminal: no popup.
    let mine = pane("mine");
    live.run("herdr", &["pane", "run", &mine, "corral config agents on"]);
    wait_for(Duration::from_secs(10), "the change", || settings().contains(r#""agents":"on""#));
}

/// A request that never gets to run is in the audit log too, with why: here a
/// second agent gives up waiting for its turn.
#[test]
#[ignore]
fn requests_that_never_run_are_audited() {
    let live = Live::start("audit");
    let first_code = format!("{}; cat('first\\n')", live.hold("first"));
    let (first, second) = std::thread::scope(|s| {
        let first = s.spawn(|| live.eval(&[&first_code]));
        live.wait_held("first");
        let second = live.eval(&["--timeout", "0.5", "--wait-idle", "0.5", "cat('second\\n')"]);
        live.release("first");
        (first.join().unwrap(), second)
    });
    assert_eq!(first.0, 0, "{}", first.1);
    assert_eq!(second.0, 2, "{}", second.1);
    assert!(second.1.contains("nothing ran, its turn didn't come: the R console has been running another request for")
            && second.1.contains("first.held") && second.1.contains("corral run"), "{}", second.1);
    let audit = std::fs::read_to_string(live.dir.join("state/corral/audit.jsonl")).unwrap();
    let line = audit.lines().find(|l| l.contains("second")).unwrap_or_else(|| panic!("not in the audit log:\n{audit}"));
    assert!(line.contains(r#""decision":"not run""#) && line.contains(r#""status":"queue timeout""#), "{line}");
}

/// Update from the palette runs in a popup: it says what it found (here, a Corral
/// with no install record, so nothing is replaced) and waits for Enter to close.
#[test]
#[ignore]
fn update_from_the_palette_runs_in_a_popup() {
    let live = Live::start("update");
    live.link_plugin();
    // The popup's program, in a pane of its own so its screen can be read.
    let split = live.run("herdr", &["pane", "split", &live.console, "--direction", "down"]);
    let pane = field(&split, "pane_id").unwrap_or_else(|| panic!("no pane in {split}"));
    live.run("herdr", &["pane", "run", &pane, "corral _update"]);
    live.wait_screen(&pane, &["Press Enter to close."]);
    let screen = live.screen(&pane);
    // A version commit runs these tests before its tag: then this corral is newer
    // than the latest published one, and saying so is the right answer too.
    assert!(screen.contains("is the latest version") || screen.contains("update it there")
            || screen.contains("newer than the latest"), "{screen}");
    live.run("herdr", &["pane", "send-text", &pane, "\r"]);
    wait_for(Duration::from_secs(10), "the popup to close on Enter", || !live.screen(&pane).trim_end().ends_with("Press Enter to close."));

    // From the palette: the action opens that popup, once the pane's one is gone.
    wait_for(Duration::from_secs(10), "the pane's corral _update to end", || live.running("_update") == 0);
    live.run("herdr", &["plugin", "action", "invoke", "update", "--plugin", "corral"]);
    wait_for(Duration::from_secs(20), "the update popup", || live.running("_update") > 0);
}

/// A shell that asks something as it starts (zsh's compinit does, about insecure
/// folders) takes the first key typed as its answer. Corral's commands still start
/// whole in every pane: the console, and the variables.
#[test]
#[ignore]
fn a_shell_that_asks_at_startup_still_starts_corral() {
    let ask = std::env::temp_dir().join(format!("corral-asking-shell-{}", std::process::id()));
    std::fs::write(&ask, "#!/bin/bash\nread -r -n 1 -p 'Ignore insecure directories and continue [y] or abort compinit [n]? ' answer\necho\nexec bash --norc --noprofile \"$@\"\n").unwrap();
    std::fs::set_permissions(&ask, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let live = Live::start_with("asks", &[("SHELL", ask.to_str().unwrap())]);
    let _ = std::fs::remove_file(&ask);
    let (code, text) = live.eval(&[r#"cat("works\n")"#]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("works"), "{text}");
    let panes = live.run("herdr", &["pane", "list"]);
    let vars = panes.split("\"pane_id\":\"").skip(1).find(|p| p.contains("corral:vars"))
        .and_then(|p| p.split('"').next()).unwrap_or_else(|| panic!("no variables pane in {panes}")).to_string();
    wait_for(Duration::from_secs(10), "the variables pane", || {
        live.run("herdr", &["pane", "process-info", "--pane", &vars]).contains("corral")
    });
    let screen = live.screen(&vars);
    assert!(!screen.contains("command not found"), "{screen}");
}

/// Without `corral config agent`, the agent pane runs the first agent installed:
/// here only opencode is (a stand-in for it), not Claude Code, and the layout
/// opens opencode.
#[test]
#[ignore]
fn the_agent_pane_runs_the_agent_that_is_installed() {
    let live = Live::start("agentpick");
    let fake = live.dir.join("bin/opencode");
    std::fs::write(&fake, "#!/bin/sh\necho 'opencode is running'\nexec sleep 600\n").unwrap();
    std::fs::set_permissions(&fake, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let herdr = String::from_utf8(Command::new("sh").args(["-c", "command -v herdr"]).output().unwrap().stdout).unwrap();
    let created = live.run("herdr", &["workspace", "create", "--cwd", live.dir.join("proj").to_str().unwrap()]);
    let ws = field(&created, "workspace_id").expect("no workspace");
    // A PATH with no agent but the stand-in: no Claude Code, Codex or Gemini CLI.
    let out = live.command("corral").env_remove("CORRAL_AGENT")
        .env("PATH", format!("{}:/usr/local/bin:/usr/bin:/bin", live.dir.join("bin").display()))
        .env("HERDR_BIN_PATH", herdr.trim()).env("HERDR_WORKSPACE_ID", &ws)
        .args(["layout", "--editor", ""]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    wait_for(Duration::from_secs(20), "opencode in the agent pane", || {
        let panes = live.run("herdr", &["pane", "list", "--workspace", &ws]);
        panes.split("\"pane_id\":\"").skip(1).filter_map(|p| p.split('"').next())
            .any(|p| live.screen(p).contains("opencode is running"))
    });
}

/// After an update, opening the workspace shows what's new, once: the release notes
/// since the version you had, in a popup that scrolls and closes on Enter. A fresh
/// install shows nothing, and once shown, opening the workspace again doesn't either.
#[test]
#[ignore]
fn an_update_shows_whats_new_once() {
    let live = Live::start("news");
    live.link_plugin();
    let version = env!("CARGO_PKG_VERSION");
    let state = live.dir.join("state/corral");
    let seen = state.join("news.json");
    let seen_now = || std::fs::read_to_string(&seen).unwrap_or_default();
    // This test's processes running `corral NAME`, its popups among them.
    let running = |name: &str| live.running(name);

    // A fresh install (no record, here) opened the workspace without notes to show.
    assert!(!seen.exists(), "a fresh install showed what's new: {}", seen_now());

    // The popup's program in a pane of its own, so its screen can be read: an update
    // from 0.3.3 shows the notes from 0.3.4 to this one, newest first.
    std::fs::write(state.join("install.json"), format!(r#"{{"version":"{version}","updated_from":"0.3.3"}}"#)).unwrap();
    let split = live.run("herdr", &["pane", "split", &live.console, "--direction", "down"]);
    let pane = field(&split, "pane_id").unwrap_or_else(|| panic!("no pane in {split}"));
    live.run("herdr", &["pane", "run", &pane, "corral _news"]);
    live.wait_screen(&pane, &[&format!("What's new in Corral {version}"), &format!("0.3.4 to {version}"),
                              &format!("Corral {version}"), "Enter or Esc close"]);
    assert!(seen_now().contains(version), "the popup didn't mark the notes seen: {}", seen_now());
    // It scrolls: G goes to the end, the last words of the oldest version's notes.
    live.run("herdr", &["pane", "send-text", &pane, "G"]);
    live.wait_screen(&pane, &["standard and sensitive ask for every request."]);
    assert!(!live.screen(&pane).contains("more lines"), "{}", live.screen(&pane));
    live.run("herdr", &["pane", "send-text", &pane, "\r"]);
    wait_for(Duration::from_secs(10), "the popup to close on Enter", || !live.screen(&pane).contains("Enter or Esc close"));

    // Opening the workspace after the update: the popup opens by itself, once the
    // layout is ready.
    std::fs::remove_file(&seen).unwrap();
    let out = live.corral(&["layout", "--editor", ""]);
    assert!(out.status.success(), "corral layout: {}", String::from_utf8_lossy(&out.stderr));
    wait_for(Duration::from_secs(20), "the what's new popup", || running("_news") > 0);
    wait_for(Duration::from_secs(10), "the notes marked seen", || seen_now().contains(version));
    let popups = running("_news");

    // Opening it again: nothing new, no popup.
    let out = live.corral(&["layout", "--editor", ""]);
    assert!(out.status.success(), "corral layout: {}", String::from_utf8_lossy(&out.stderr));
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(running("_news-due"), 0, "a second layout looked for news to show");
    assert!(running("_news") <= popups, "what's new opened twice");
}

/// A refusal can say why: r on the approval popup opens a line for it, and Enter refuses
/// with it. The agent gets the user's words with the refusal, so its next request can take
/// another way, and the audit log keeps them.
#[test]
#[ignore]
fn a_refusal_tells_the_agent_why() {
    let live = Live::start("refusewhy");
    live.link_plugin();
    live.config(r#"{"agents":"balanced","update_check":"off"}"#);
    let why = "keep it as the raw data";
    // A full line, as the skill asks for one: the risky step first, what it touches and
    // why the task needs it, then what the code does and what for (259 characters).
    let purpose = "Overwrites out.csv, which the weekly report reads, with the cleaned table: \
                   drops the 41 test patients, recodes the diagnoses into ICD-10 chapters \
                   and keeps one row per patient and visit date, so the report counts \
                   each visit once instead of once per lab result";

    // The popup itself, in a pane of its own so its screen can be read and typed into.
    let request = live.dir.join("request.json");
    let decision = live.dir.join("request.decision");
    // Corral's reasons take three rows on this narrow pane: with them and the agent's line,
    // the code must still show above the keys.
    std::fs::write(&request, format!(r#"{{"code":"write.csv(df, \"out.csv\")","lang":"r","output":"full",
                                         "why":["writes or moves files","deletes files: unlink (out-old.csv, out-draft.csv)","reaches the network: download.file"],
                                         "purpose":"{purpose}","decision":"{}"}}"#,
                                     decision.display())).unwrap();
    let split = live.run("herdr", &["pane", "split", &live.console, "--direction", "down"]);
    let pane = field(&split, "pane_id").unwrap_or_else(|| panic!("no pane in {split}"));
    live.run("herdr", &["pane", "run", &pane, &format!("CORRAL_REQUEST={} corral _approve", request.display())]);
    // Its last row fits the pane: the words get shorter when it's narrow. The agent's
    // words come first, as its own, then why Corral asks, then the code: on a short pane
    // the agent's words give way, so the code isn't pushed under the keys.
    live.wait_screen(&pane, &["n refuse", "The agent says: Overwrites out.csv,", "Asks because it writes or moves files",
                              "reaches the network: download.file", "1  write.csv(df, \"out.csv\")"]);
    // The agent's line wraps at whole words, and one cut short on a narrow pane ends with
    // " …": a row cut mid-word ("weekl" / "y report") reads worse than the words.
    let screen = live.screen(&pane);
    let said = format!("The agent says: {purpose}");
    let rows: Vec<&str> = screen.lines().map(str::trim).skip_while(|l| !l.starts_with("The agent says:"))
        .take_while(|l| !l.starts_with("Asks because")).collect();
    assert!(!rows.is_empty(), "{screen}");
    for word in rows.iter().flat_map(|r| r.split_whitespace()).filter(|w| *w != "…") {
        assert!(said.split_whitespace().any(|w| w == word), "{word:?} isn't a whole word of the agent's line:\n{screen}");
    }
    if rows.join(" ").split_whitespace().filter(|w| *w != "…").count() < said.split_whitespace().count() {
        assert!(rows.last().is_some_and(|r| r.ends_with(" …")), "{screen}");
    }
    std::thread::sleep(Duration::from_millis(700)); // past the popup's guard against stray keys
    live.run("herdr", &["pane", "send-text", &pane, "r"]);
    live.wait_screen(&pane, &["Why"]);
    live.run("herdr", &["pane", "send-text", &pane, why]);
    live.run("herdr", &["pane", "send-keys", &pane, "enter"]);
    wait_for(Duration::from_secs(10), "the popup's answer", || decision.exists());
    assert_eq!(std::fs::read_to_string(&decision).unwrap(), format!("refuse\n{why}"));

    // What the agent gets from a refusal with a note, and what the audit log keeps.
    let target = live.dir.join("out.csv");
    std::fs::write(&target, "a\n1\n").unwrap();
    let delete = format!("unlink(\"{}\")", target.display());
    let (code, text, request) = std::thread::scope(|s| {
        let asking = s.spawn(|| live.eval(&["--why", "Removes the old export\nbefore the new one", &delete]));
        let request = live.answer_popup(&[], &format!("refuse\n{why}"));
        let (code, text) = asking.join().unwrap();
        (code, text, request)
    });
    assert_eq!(code, 3, "{text}");
    // The agent's --why reaches the popup as one line, and the audit log keeps it.
    assert!(request.contains(r#""purpose":"Removes the old export before the new one""#), "{request}");
    assert!(text.contains("They said why") && text.contains(&format!("\"{why}\"")), "{text}");
    assert!(target.exists(), "the refused delete ran");
    let audit = std::fs::read_to_string(live.dir.join("state/corral/audit.jsonl")).unwrap();
    assert!(audit.contains(&format!(r#""note":"{why}""#)), "{audit}");
    assert!(audit.contains(r#""purpose":"Removes the old export before the new one""#), "{audit}");
}

/// A yes holds for the rest of the session when the popup names exactly what it allows,
/// with 1 for this once only; when the name covers more, Enter is for this once and `a`
/// for the session. The popup says which, and the keys do what it says.
#[test]
#[ignore]
fn a_yes_holds_for_the_session_when_its_name_is_exact() {
    let live = Live::start("yesholds");
    live.link_plugin();
    live.config(r#"{"agents":"balanced","update_check":"off"}"#);
    // The popup itself, in a pane where its keys can be pressed.
    let split = live.run("herdr", &["pane", "split", &live.console, "--direction", "down"]);
    let pane = field(&split, "pane_id").unwrap_or_else(|| panic!("no pane in {split}"));
    let press = |n: usize, keeps: bool, says: &[&str], key: &str| {
        let (request, decision) = (live.dir.join(format!("request-{n}.json")), live.dir.join(format!("request-{n}.decision")));
        std::fs::write(&request, format!(r#"{{"code":"step_{n}()","lang":"r","output":"full","why":["reads credentials or secret files: Sys.getenv"],
                                             "allow":"Sys.getenv (a.R)","yes_keeps":{keeps},"decision":"{}"}}"#, decision.display())).unwrap();
        live.run("herdr", &["pane", "run", &pane, &format!("clear; CORRAL_REQUEST={} corral _approve", request.display())]);
        let code = format!("step_{n}()");
        live.wait_screen(&pane, &[&[code.as_str()], says].concat());
        std::thread::sleep(Duration::from_millis(700)); // past the popup's guard against stray keys
        live.run("herdr", &["pane", if key == "enter" { "send-keys" } else { "send-text" }, &pane, key]);
        wait_for(Duration::from_secs(10), "the popup's answer", || decision.exists());
        std::fs::read_to_string(&decision).unwrap()
    };
    assert_eq!(press(1, true, &["don't ask again", "1 o"], "enter"), "run-session");
    assert_eq!(press(2, true, &["don't ask again"], "1"), "run");
    assert_eq!(press(3, false, &["Enter run it", "a "], "enter"), "run");
    assert_eq!(press(4, false, &["Enter run it"], "a"), "run-session");

    // What the popup is given: exact for a credential by its name, not for one the code makes up.
    let proj = live.dir.join("proj");
    std::fs::write(proj.join("keys.R"), "k <- nchar(Sys.getenv('DB_PASSWORD'))\n").unwrap();
    let ask = |code: &str, word: &str| {
        let ((status, text), request) = std::thread::scope(|s| {
            let asking = s.spawn(|| live.eval(&[code]));
            let request = live.answer_popup(&[], word);
            (asking.join().unwrap(), request)
        });
        assert_eq!(status, 0, "{text}");
        request
    };
    let exact = ask("source('keys.R')", "run-session");
    assert!(exact.contains(r#""allow":"$DB_PASSWORD""#) && exact.contains(r#""yes_keeps":true"#), "{exact}");
    let (status, text) = live.eval(&["source('keys.R'); cat('again', k, '\\n')"]);
    assert!(status == 0 && text.contains("again"), "{text}");
    let wide = ask("v <- paste('a', 'token'); cat(nchar(Sys.getenv(v)))", "run");
    assert!(wide.contains(r#""allow":"Sys.getenv""#) && wide.contains(r#""yes_keeps":false"#), "{wide}");
}

/// A yes to what is named exactly is for the project: a new session of it doesn't ask. A
/// script that changed does, and so does one told something by a variable; `corral profile`
/// lists what you allowed and `--forget` asks again.
#[test]
#[ignore]
fn an_exact_yes_outlives_the_session() {
    let live = Live::start_full("yesproject", &[], |proj| {
        std::fs::write(proj.join("keys.R"), "k <- nchar(Sys.getenv('DB_PASSWORD'))\n").unwrap();
        std::fs::write(proj.join("tool.R"), "v <- system2('echo', 'tool one', stdout = TRUE); cat(v, Sys.getenv('REGISTER'), '\\n')\n").unwrap();
    });
    let proj = live.dir.join("proj");
    live.link_plugin();
    live.config(r#"{"agents":"balanced","update_check":"off"}"#);
    // A request that asks, answered with `word`, and one that must not.
    let asked = |word: &str, run: &(dyn Fn() -> (i32, String) + Sync)| {
        std::thread::scope(|s| {
            let asking = s.spawn(run);
            let request = live.answer_popup(&[], word);
            (asking.join().unwrap(), request)
        })
    };
    let unasked = |run: &(dyn Fn() -> (i32, String) + Sync)| {
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        std::thread::scope(|s| {
            s.spawn(|| done_tx.send(run()).unwrap());
            done_rx.recv_timeout(Duration::from_secs(30)).unwrap_or_else(|_| {
                live.answer_popup(&[], "refuse");
                panic!("this asked, and shouldn't have")
            })
        })
    };
    let job = |register: bool| {
        let mut c = live.command("corral");
        c.env("HERDR_ENV", "1").env("HERDR_PANE_ID", &live.agent).args(["run", "tool.R"]).stdin(Stdio::null());
        if register {
            c.env("REGISTER", "yes");
        }
        let out = c.output().unwrap();
        (out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr))
    };
    let ((status, text), request) = asked("run-session", &|| live.eval(&["source('keys.R')"]));
    assert!(status == 0 && request.contains(r#""lasts":true"#), "{request}\n{text}");
    let ((status, text), request) = asked("run-session", &|| live.eval(&["source('tool.R')"]));
    assert!(status == 0 && request.contains(r#""lasts":true"#) && request.contains("system2 (tool.R)"), "{request}\n{text}");
    // One that covers more than its name stays in the session.
    let ((status, text), request) = asked("run", &|| live.eval(&["v <- paste('a', 'token'); cat(nchar(Sys.getenv(v)))"]));
    assert!(status == 0 && request.contains(r#""lasts":false"#), "{request}\n{text}");

    // Another R session in the same console.
    std::thread::sleep(Duration::from_secs(6)); // a kernel that crashes on starting isn't started again
    let old = live.kernel_pid();
    Command::new("kill").args(["-9", &old.to_string()]).status().unwrap();
    wait_for(Duration::from_secs(30), "a new R session", || live.session("r").is_some_and(|(p, _)| p != old));
    let profile = live.run("corral", &["profile", "--json"]);
    assert!(profile.contains(r#""session_allows":[]"#) && profile.contains(r#""project_allows":["secrets: $DB_PASSWORD","system: system2 (tool.R)"]"#), "{profile}");
    let (status, text) = unasked(&|| live.eval(&["source('keys.R'); source('tool.R')"]));
    assert!(status == 0 && text.contains("tool one"), "{text}");
    let (status, text) = unasked(&|| job(false));
    assert!(status == 0 && text.contains("tool one"), "{text}");
    // The same script told to do something else asks, and that yes is this session's.
    let ((status, text), request) = asked("run-session", &|| job(true));
    assert!(status == 0 && text.contains("tool one yes") && request.contains(r#""lasts":false"#), "{request}\n{text}");
    // Changed, it isn't the one you allowed: a yes to it is for the project again.
    live.run("corral", &["profile", "--forget"]);
    let ((status, text), _) = asked("run-session", &|| live.eval(&["source('tool.R')"]));
    assert_eq!(status, 0, "{text}");
    let session = live.session_id("r");
    std::fs::remove_file(live.dir.join(format!("state/corral/sessions/{session}/allowed.json"))).unwrap();
    assert_eq!(unasked(&|| live.eval(&["source('tool.R')"])).0, 0);
    std::fs::write(proj.join("tool.R"), "v <- system2('echo', 'tool two', stdout = TRUE); cat(v, '\\n')\n").unwrap();
    let ((status, text), request) = asked("refuse", &|| live.eval(&["source('tool.R')"]));
    assert!(status == 3 && request.contains("system2 (tool.R)"), "{request}\n{text}");
    // The log says which were for the project, and the file is yours alone.
    let audit = std::fs::read_to_string(live.dir.join("state/corral/audit.jsonl")).unwrap();
    assert_eq!(audit.lines().filter(|l| l.contains(r#""granted_for":"project""#)).count(), 3, "{audit}");
    assert!(live.run("corral", &["audit", "--summary"]).contains("You allowed for the project"));
    let mode = std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(live.dir.join("state/corral/allowed-projects.json")).unwrap().permissions());
    assert_eq!(mode & 0o777, 0o600);
}

/// A script that deletes asks once while it doesn't change, nor what it is told: a yes is for
/// the session. A change in it or in a script it loads, another variable, the same delete typed
/// in a request, or a new session asks.
#[test]
#[ignore]
fn a_scripts_deletes_ask_once_while_it_is_the_same() {
    let script = |out: &str, shown: &str| format!(
        "source('paths.R')\nold <- list.files(file.path(ROOT, '{out}'), full.names = TRUE)\nunlink(old)\ncat('{shown}', length(old), Sys.getenv('REGISTER'), '\\n')\n");
    let live = Live::start_full("deletes", &[], |proj| {
        std::fs::write(proj.join("paths.R"), "ROOT <- '.'\n").unwrap();
        std::fs::write(proj.join("clean.R"), script("out", "first")).unwrap();
        std::fs::write(proj.join("clean.py"), "import os\nOUT = 'out'\nfor p in os.listdir(OUT):\n    os.remove(os.path.join(OUT, p))\nprint('first')\n").unwrap();
        for d in ["out", "other"] {
            std::fs::create_dir_all(proj.join(d)).unwrap();
            std::fs::write(proj.join(d).join("a.csv"), "x").unwrap();
        }
    });
    let proj = live.dir.join("proj");
    live.link_plugin();
    live.config(r#"{"agents":"balanced","update_check":"off"}"#);
    let job = |script: &str, register: bool| {
        let mut c = live.command("corral");
        c.env("HERDR_ENV", "1").env("HERDR_PANE_ID", &live.agent).args(["run", script]).stdin(Stdio::null());
        if register {
            c.env("REGISTER", "1");
        }
        let out = c.output().unwrap();
        (out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr))
    };
    let asked = |word: &str, run: &(dyn Fn() -> (i32, String) + Sync)| {
        std::thread::scope(|s| {
            let asking = s.spawn(run);
            let request = live.answer_popup(&[], word);
            (asking.join().unwrap(), request)
        })
    };
    let unasked = |run: &(dyn Fn() -> (i32, String) + Sync)| {
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        std::thread::scope(|s| {
            s.spawn(|| done_tx.send(run()).unwrap());
            done_rx.recv_timeout(Duration::from_secs(30)).unwrap_or_else(|_| {
                live.answer_popup(&[], "refuse");
                panic!("this asked, and shouldn't have")
            })
        })
    };
    let ((status, text), request) = asked("run-session", &|| job("clean.R", false));
    assert!(status == 0 && text.contains("first 1") && !proj.join("out/a.csv").exists(), "{text}");
    assert!(request.contains(r#""yes_keeps":true"#) && request.contains(r#""lasts":false"#) && request.contains("unlink (clean.R) while the script doesn't change"), "{request}");
    // The same script over what is there now.
    std::fs::write(proj.join("out/b.csv"), "x").unwrap();
    let (status, text) = unasked(&|| job("clean.R", false));
    assert!(status == 0 && text.contains("first 1") && !proj.join("out/b.csv").exists(), "{text}");
    // Told something else, changed, or with another script to load, it asks.
    assert_eq!(asked("refuse", &|| job("clean.R", true)).0.0, 3);
    std::fs::write(proj.join("clean.R"), script("other", "first")).unwrap();
    assert_eq!(asked("refuse", &|| job("clean.R", false)).0.0, 3);
    std::fs::write(proj.join("clean.R"), script("out", "first")).unwrap();
    std::fs::write(proj.join("paths.R"), "ROOT <- '..'\n").unwrap();
    assert_eq!(asked("refuse", &|| job("clean.R", false)).0.0, 3);
    // And as it was, it is the one allowed.
    std::fs::write(proj.join("paths.R"), "ROOT <- '.'\n").unwrap();
    assert_eq!(unasked(&|| job("clean.R", false)).0, 0);
    // Allowed, and waiting for its turn while a script it loads changes: it doesn't run.
    std::fs::write(proj.join("out/c.csv"), "x").unwrap();
    let mut held: Vec<Child> = ["a", "b", "c"].iter().map(|name| {
        let child = live.command("corral").env("HERDR_ENV", "1").env("HERDR_PANE_ID", &live.agent).args(["run", "-e", &live.hold(name)])
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        live.wait_held(name);
        child
    }).collect();
    let (status, text) = std::thread::scope(|s| {
        let waits = s.spawn(|| job("clean.R", false));
        wait_for(Duration::from_secs(20), "clean.R in line", || live.run("corral", &["jobs", "--json"]).contains("\"waiting\""));
        std::fs::write(proj.join("paths.R"), "ROOT <- '..'\n").unwrap();
        ["a", "b", "c"].iter().for_each(|name| live.release(name));
        waits.join().unwrap()
    });
    assert!(held.iter_mut().all(|h| h.wait().unwrap().success()));
    assert!(status == 2 && text.contains("changed since it was asked for") && proj.join("out/c.csv").exists(), "{status} {text}");
    std::fs::write(proj.join("paths.R"), "ROOT <- '.'\n").unwrap();
    // In the console, where the code can't say what the session holds, it asks each time.
    let ((status, _), request) = asked("refuse", &|| live.eval(&["source('clean.R')"]));
    assert!(status == 3 && request.contains("unlink (clean.R)") && !request.contains("while it deletes"), "{request}");
    assert!(proj.join("other/a.csv").exists());

    // Neither the log nor what lists it shows the mark, and it isn't for the project.
    let audit = std::fs::read_to_string(live.dir.join("state/corral/audit.jsonl")).unwrap();
    assert!(audit.contains(r#""granted":["deletes: unlink (clean.R)"]"#) && audit.contains(r#""allowed":["deletes: unlink (clean.R)"]"#), "{audit}");
    let profile = live.run("corral", &["profile", "--json"]);
    assert!(profile.contains(r#""session_allows":["deletes: unlink (clean.R)"]"#) && profile.contains(r#""project_allows":[]"#), "{profile}");
    live.run("corral", &["profile", "--forget"]);
    assert_eq!(asked("refuse", &|| job("clean.R", false)).0.0, 3);
}

/// What an agent's requests changed in the data, request by request: the rows a filter
/// dropped and a column added in R, a table filtered and one removed in Python. A request
/// that changed no data isn't listed, and the script carries the same lines as comments.
#[test]
#[ignore]
fn the_audit_lists_what_agents_changed_in_the_data() {
    let live = Live::start("auditchanges");
    live.link_plugin();
    assert_eq!(live.eval(&["sales <- data.frame(id = 1:10000, amount = c(rep(-1, 588), rep(5, 9412)))"]).0, 0);
    // A binding that fails when read doesn't keep the others from being measured.
    assert_eq!(live.eval(&["makeActiveBinding('unavailable', function() stop('offline'), globalenv())"]).0, 0);
    let (code, text) = live.eval(&["sales <- sales[sales$amount > 0, ]\nsales$net <- sales$amount * 0.8"]);
    assert_eq!(code, 0, "{text}");
    // The agent hears it right away, not only the audit log.
    assert!(text.contains("[corral] data: sales: 10,000 → 9,412 rows (-588), 2 → 3 columns (+1)"), "{text}");
    let (code, text) = live.eval(&["x <- 1"]);
    assert_eq!(code, 0, "{text}");
    assert!(!text.contains("[corral] data:") && !text.contains("[corral] noted"), "{text}");
    let changes = live.run("corral", &["audit", "--changes"]);
    assert!(changes.contains("sales: new, 10,000 × 2"), "{changes}");
    assert!(changes.contains("sales: 10,000 → 9,412 rows (-588), 2 → 3 columns (+1)"), "{changes}");
    assert!(changes.contains("2 of 4 requests recorded changes") && changes.contains("Their code: corral audit --script\n"), "{changes}");
    let script = live.run("corral", &["audit", "--script"]);
    assert!(script.contains("#   sales: 10,000 → 9,412 rows (-588), 2 → 3 columns (+1)\n"), "{script}");
    // A model fitted is noted, the agent hears it, and the summary counts it.
    let (code, text) = live.eval(&["fit <- lm(amount ~ id, sales)\nt.test(id ~ I(id > 5000), sales)$p.value"]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("[corral] noted for the user's review: fits a model or runs a statistical test: lm, t.test"), "{text}");
    let summary = live.run("corral", &["audit", "--summary"]);
    assert!(summary.contains("1 fitted a model or ran a statistical test (lm, t.test): corral audit --noted"), "{summary}");

    let py = "import pyarrow as pa, pyarrow.compute as pc\nt = pa.table({'a': [1, 2, 3, 4]})\ntmp = pa.table({'b': [1]})";
    assert_eq!(live.eval(&["--lang", "python", py]).0, 0);
    assert_eq!(live.eval(&["--lang", "python", "t = t.filter(pc.greater(t['a'], 2))\ndel tmp"]).0, 0);
    let today = live.run("corral", &["audit", "--changes", "--today"]);
    assert!(today.contains("t: 4 → 2 rows (-2)") && today.contains("tmp: removed (it was 1 × 1)"), "{today}");
    // A day's report points to a day's script.
    assert!(today.contains("corral audit --script --today"), "{today}");
}

/// A result no file of the project can make again: written by a script from outside the
/// project (an agent's own folder), run with source() or given with --file. The request's
/// line in the log names the script, the agent hears it with the file, and --changes and
/// the summary mark it. A script of the project's own isn't marked.
#[test]
#[ignore]
fn a_result_written_by_code_from_outside_the_project_is_marked() {
    let live = Live::start("outsidecode");
    let away = live.dir.join("agent-tmp");
    std::fs::create_dir_all(&away).unwrap();
    std::fs::write(away.join("table.R"), "dir.create('results', showWarnings = FALSE)\nwrite.csv(data.frame(a = 1:3), 'results/t2.csv', row.names = FALSE)\n").unwrap();
    std::fs::write(away.join("more.R"), "write.csv(data.frame(c = 1), 'results/t4.csv', row.names = FALSE)\n").unwrap();
    let table = away.join("table.R").display().to_string();
    let (code, text) = live.eval(&[&format!("source('{}')", away.join("table.R").display())]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("[corral] file: results/t2.csv: new, 10 B")
            && text.contains(&format!("[corral] file: its code runs a script from outside the project ({table})")), "{text}");
    std::fs::write(live.dir.join("proj/make.R"), "write.csv(data.frame(b = 1), 'results/t3.csv', row.names = FALSE)\n").unwrap();
    let (code, text) = live.eval(&["source('make.R')"]);
    assert!(code == 0 && text.contains("results/t3.csv: new") && !text.contains("outside the project"), "{text}");
    let more = away.join("more.R").display().to_string();
    let (code, text) = live.eval(&["--file", &more]);
    assert!(code == 0 && text.contains("results/t4.csv: new") && text.contains(&format!("runs a script from outside the project ({more})")), "{text}");
    // Code given in the arguments runs instead of --file's: the file isn't named.
    let (code, text) = live.eval(&["--file", &more, "write.csv(data.frame(d = 1), 'results/t5.csv', row.names = FALSE)"]);
    assert!(code == 0 && text.contains("results/t5.csv: new") && !text.contains("outside the project"), "{text}");
    let log = std::fs::read_to_string(live.dir.join("state/corral/audit.jsonl")).unwrap();
    let lines: Vec<&str> = log.lines().collect();
    assert!(lines[0].contains(&format!(r#""code_outside":["{table}"]"#)) && !lines[1].contains("code_outside"), "{log}");
    let summary = live.run("corral", &["audit", "--summary"]);
    assert!(summary.contains(&format!("! 2 wrote the project's files with code that runs a script from outside it, such as results/t2.csv with {table}")), "{summary}");
    let changes = live.run("corral", &["audit", "--changes"]);
    assert!(changes.matches("runs a script from outside the project").count() == 2, "{changes}");
}

/// A team's results go to a shared folder the project only names: what a request writes
/// there is in its line of the log, by its whole path and with its SHA-256, in R and in
/// Python, from a path longer than the variables pane shows. The agent hears it; a request
/// that doesn't write there names nothing, and what the project's own files did stays apart.
#[test]
#[ignore]
fn the_audit_keeps_what_a_request_writes_in_a_shared_folder() {
    let live = Live::start("shared");
    live.link_plugin();
    let shared = live.dir.join("OneDrive - A Company With Quite a Long Name/Everything the Analysis Team Shares");
    let figures = shared.join("survey/outputs/figures");
    std::fs::create_dir_all(&figures).unwrap();
    std::fs::create_dir_all(shared.join("another-project")).unwrap();
    std::fs::write(figures.join("old.csv"), "x").unwrap();
    let paths = format!("PATH_SHARED <- '{}'\nPATH_FIGURES <- file.path(PATH_SHARED, 'survey', 'outputs', 'figures')", shared.display());
    let (code, text) = live.eval(&[&paths]);
    assert!(code == 0 && !text.contains("[corral] file"), "{text}");
    let write = "d <- data.frame(a = 1:3)\nwrite.csv(d, file.path(PATH_FIGURES, 'old.csv'), row.names = FALSE)\ndir.create(file.path(PATH_FIGURES, 'by_region'))\nwrite.csv(d, file.path(PATH_FIGURES, 'by_region', 'n.csv'), row.names = FALSE)\nwrite.csv(d, 'here.csv', row.names = FALSE)";
    let (code, text) = live.eval(&[write]);
    assert_eq!(code, 0, "{text}");
    let shown = figures.display();
    assert!(text.contains("[corral] file: here.csv: new, 10 B") && text.contains(&format!("[corral] file: {shown}/old.csv: changed, 10 B"))
            && text.contains(&format!("[corral] file: {shown}/by_region/n.csv: new, 10 B")), "{text}");
    let (code, text) = live.eval(&["nrow(read.csv(file.path(PATH_FIGURES, 'old.csv')))"]);
    assert!(code == 0 && !text.contains("[corral] file"), "{text}");

    let summary = live.run("corral", &["audit", "--summary"]);
    assert!(summary.contains("1 wrote, changed or removed files in the project (1 files)")
            && summary.contains("1 wrote, changed or removed files outside the project (2 files)"), "{summary}");

    let py = format!("from pathlib import Path\nOUT = Path('{}')", figures.display());
    assert_eq!(live.eval(&["--lang", "python", &py]).0, 0);
    let (code, text) = live.eval(&["--lang", "python", "n = (OUT / 'py.txt').write_text('abc')\n(OUT / 'old.csv').unlink()"]);
    assert!(code == 0 && text.contains(&format!("{shown}/py.txt: new, 3 B")) && text.contains(&format!("{shown}/old.csv: removed")), "{text}");

    let log = std::fs::read_to_string(live.dir.join("state/corral/audit.jsonl")).unwrap();
    let lines: Vec<&str> = log.lines().collect();
    let sha = "8635b1e781ed92d224c17f29bc14eef3850cb551b869bcfbd067217887cc54d7";
    assert!(lines[1].contains(&format!(r#""path":"{shown}/old.csv","change":"changed","size":10,"sha256":"{sha}""#)), "{}", lines[1]);
    assert!(!lines[2].contains(r#""files""#) && !log.contains("outside_unread"), "{log}");
    // sha256("abc")
    assert!(lines[4].contains("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"), "{}", lines[4]);
    // The whole path is Corral's to use: an agent's list of variables keeps the preview.
    let vars = live.run("corral", &["vars", "--json"]);
    assert!(vars.contains("\"OUT\"") && !vars.contains(r#""path""#), "{vars}");
}

/// What the session and the project's folder measured about each request, in the audit
/// log: the files it wrote, with their SHA-256; its warnings; random numbers drawn before
/// a seed was set and after; and the packages in use, with their versions. In R and in
/// Python; the agent hears the files and an unseeded draw right away.
#[test]
#[ignore]
fn the_audit_keeps_what_the_session_measured() {
    let live = Live::start("auditfacts");
    live.link_plugin();
    let (code, text) = live.eval(&["dir.create('results')\nwrite.csv(data.frame(a = 1:3), 'results/t1.csv', row.names = FALSE)"]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("[corral] file: results/t1.csv: new, 10 B"), "{text}");
    let (code, text) = live.eval(&["x <- as.numeric(c('1', 'a'))\nz <- rnorm(3)"]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("[corral] it drew random numbers with no seed set in this session"), "{text}");
    let (code, text) = live.eval(&["set.seed(42)\nz <- rnorm(3)"]);
    assert_eq!(code, 0, "{text}");
    assert!(!text.contains("no seed set"), "{text}");
    // Later draws count as seeded: the seed was set in this session.
    let (code, text) = live.eval(&["w <- sample(10)"]);
    assert_eq!(code, 0, "{text}");
    assert!(!text.contains("no seed set"), "{text}");

    let entries: Vec<String> = std::fs::read_to_string(live.dir.join("state/corral/audit.jsonl")).unwrap().lines().map(String::from).collect();
    let wrote = &entries[0];
    // sha256 of what write.csv wrote: "\"a\"\n1\n2\n3\n".
    assert!(wrote.contains(r#""path":"results/t1.csv","change":"new","size":10,"sha256":"8635b1e781ed92d224c17f29bc14eef3850cb551b869bcfbd067217887cc54d7""#), "{wrote}");
    assert!(wrote.contains(r#""loaded":["R "#), "R's version the first time: {wrote}");
    assert!(entries[1].contains(r#""random":"unseeded""#) && entries[1].contains("coerci"), "{}", entries[1]);
    assert!(entries[2].contains(r#""random":"seeded""#) && entries[3].contains(r#""random":"seeded""#), "{entries:?}");
    let summary = live.run("corral", &["audit", "--summary"]);
    assert!(summary.contains("1 wrote, changed or removed files in the project (1 files): corral audit --changes"), "{summary}");
    assert!(summary.contains("1 gave warnings: corral audit --noted"), "{summary}");
    assert!(summary.contains("1 drew random numbers with no seed set in the session"), "{summary}");
    assert!(summary.contains("Packages in use: R "), "{summary}");
    let noted = live.run("corral", &["audit", "--noted"]);
    assert!(noted.contains("warning: ") && noted.contains("random numbers with no seed set in the session"), "{noted}");
    let changes = live.run("corral", &["audit", "--changes"]);
    assert!(changes.contains("results/t1.csv: new, 10 B"), "{changes}");
    let script = live.run("corral", &["audit", "--script"]);
    assert!(script.contains("# Packages in use: R ") && script.contains("#   results/t1.csv: new, 10 B\n"), "{script}");

    let py = "import random, warnings\nwarnings.warn('careful')\nv = random.random()\nopen('results/py.txt', 'w').write('abc')";
    let (code, text) = live.eval(&["--lang", "python", py]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("[corral] file: results/py.txt: new, 3 B") && text.contains("no seed set in this session"), "{text}");
    // Python shows its warning in the output: the agent gets it once.
    assert!(text.contains("UserWarning: careful") && !text.contains("[corral] warning"), "{text}");
    let (code, text) = live.eval(&["--lang", "python", "random.seed(1)\nv = random.random()"]);
    assert_eq!(code, 0, "{text}");
    assert!(!text.contains("no seed set"), "{text}");
    let entries: Vec<String> = std::fs::read_to_string(live.dir.join("state/corral/audit.jsonl")).unwrap().lines().map(String::from).collect();
    let py = &entries[4];
    assert!(py.contains(r#""warnings":["UserWarning: careful"]"#) && py.contains(r#""random":"unseeded""#), "{py}");
    // sha256("abc")
    assert!(py.contains("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"), "{py}");
    assert!(py.contains(r#""loaded":["Python 3."#), "{py}");
    assert!(entries[5].contains(r#""random":"seeded""#), "{}", entries[5]);

    // With review, the files are listed and hashed before the popup waits for the user:
    // what they save while it is open isn't the request's.
    live.config(r#"{"agents":"on","agent_output":"review","update_check":"off"}"#);
    let proj = live.dir.join("proj");
    let (code, text) = std::thread::scope(|s| {
        let asking = s.spawn(|| live.eval(&["--lang", "r", "writeLines('abc', 'results/r.txt')\nprint(1)"]));
        live.wait_popup(&[]);
        std::fs::write(proj.join("results/r.txt"), "edited").unwrap();
        std::fs::write(proj.join("mine.txt"), "x").unwrap();
        live.answer_popup(&[], "share");
        asking.join().unwrap()
    });
    assert_eq!(code, 0, "{text}");
    let audit = std::fs::read_to_string(live.dir.join("state/corral/audit.jsonl")).unwrap();
    let reviewed = audit.lines().last().unwrap();
    // sha256("abc\n"), what the request wrote.
    assert!(reviewed.contains(r#""path":"results/r.txt","change":"new","size":4,"sha256":"edeaaff3f1774ad2888673770c6d64097e391bc362d7d6fb34982ddf0efd18cb""#)
            && !reviewed.contains("mine.txt") && reviewed.contains(r#""shared":true"#), "{reviewed}");
}

/// corral verify reruns a script from scratch in a copy of its project, and says, with a
/// receipt, whether it ran to its end, whether its checks held and whether the files it
/// wrote are the project's; the project itself never changes. An agent's run follows its
/// rules (a download asks; refused, nothing runs), results kept from it stay kept, and a
/// run stopped at the time limit is unverified, never passed.
#[test]
#[ignore]
fn corral_verify_reruns_a_script_from_scratch() {
    let live = Live::start_full("verify", &[], |proj| {
        for d in ["data", "results", "scripts"] {
            std::fs::create_dir_all(proj.join(d)).unwrap();
        }
        std::fs::write(proj.join("study.Rproj"), "").unwrap();
        std::fs::write(proj.join("data/raw.csv"), "id,income\n1,52817\n2,40000\n3,61000\n").unwrap();
        std::fs::write(proj.join("scripts/analysis.R"), concat!(
            "df <- read.csv('data/raw.csv')\n",
            "stopifnot('one row per patient' = !anyDuplicated(df$id))\n",
            "write.csv(data.frame(n = nrow(df)), 'results/table1.csv', row.names = FALSE)\n")).unwrap();
        // What an earlier session left: a table made from other rows.
        std::fs::write(proj.join("results/table1.csv"), "\"n\"\n4\n").unwrap();
        std::fs::write(proj.join("scripts/model.py"), concat!(
            "import csv\n",
            "rows = list(csv.DictReader(open('data/raw.csv')))\n",
            "assert len(rows) == 3, 'three patients'\n",
            "assert len(rows) > 10, 'enough patients'\n")).unwrap();
        std::fs::write(proj.join("scripts/risky.R"), "download.file('https://example.com/a.csv', 'data/a.csv')\n").unwrap();
        std::fs::write(proj.join("scripts/leaks.R"), "df <- read.csv('data/raw.csv')\nstop('top income ', max(df$income))\n").unwrap();
        std::fs::write(proj.join("scripts/slow.R"), "Sys.sleep(30)\n").unwrap();
        // A script that finds its own folder and calls main() only when run as a script.
        std::fs::write(proj.join("scripts/main.R"), concat!(
            "here <- dirname(sub('^--file=', '', grep('^--file=', commandArgs(), value = TRUE)))\n",
            "main <- function() writeLines(here, 'results/main.txt')\n",
            "if (sys.nframe() == 0L) main()\n")).unwrap();
        std::fs::write(proj.join("results/main.txt"), "scripts\n").unwrap();
        // Output paths from a config that points outside the project, as to a team's shared
        // folder; and full paths, in R and in Python.
        let shared = proj.parent().unwrap().join("shared");
        std::fs::create_dir_all(&shared).unwrap();
        std::fs::write(shared.join("table.csv"), "the team's\n").unwrap();
        std::fs::create_dir_all(proj.join("config")).unwrap();
        std::fs::write(proj.join("config/paths.R"), format!("OUT <- '{}'\n", shared.display())).unwrap();
        std::fs::write(proj.join("scripts/shared.R"),
                       "source('config/paths.R')\nwrite.csv(data.frame(n = 1), file.path(OUT, 'table.csv'))\n").unwrap();
        std::fs::write(proj.join("scripts/full.R"), format!("write.csv(data.frame(n = 1), '{}/full.csv')\n", shared.display())).unwrap();
        std::fs::write(proj.join("scripts/full.py"), format!("open('{}/py.txt', 'w').write('x')\n", shared.display())).unwrap();
    });
    live.link_plugin();
    live.config(r#"{"agents":"balanced","agent_output":"full","update_check":"off"}"#);
    let proj = live.dir.join("proj");
    let said = |out: &Output| String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);

    // The project's table isn't what the script makes: it differs, and the project keeps its own.
    let out = live.corral(&["verify", "scripts/analysis.R"]);
    assert_eq!(out.status.code(), Some(1), "{}", said(&out));
    for line in ["scripts/analysis.R: it ran from start to end, but files it wrote differ from the project's (1 of 1)",
                 "Checks: 1 held, 0 failed.", "File results/table1.csv (6 B): differs from the project's.", "Receipt: "] {
        assert!(said(&out).contains(line), "{line:?} not in:\n{}", said(&out));
    }
    assert_eq!(std::fs::read_to_string(proj.join("results/table1.csv")).unwrap(), "\"n\"\n4\n", "the project changed");
    // Made by the script itself, it is verified.
    std::fs::write(proj.join("results/table1.csv"), "\"n\"\n3\n").unwrap();
    let out = live.corral(&["verify", "scripts/analysis.R"]);
    assert_eq!(out.status.code(), Some(0), "{}", said(&out));
    assert!(said(&out).contains("scripts/analysis.R: verified.") && said(&out).contains("File results/table1.csv (6 B): the same as the project's."), "{}", said(&out));
    let receipt = said(&out).split("Receipt: ").nth(1).unwrap().trim().to_string();
    let text = std::fs::read_to_string(&receipt).unwrap();
    for field in ["\"status\": \"verified\"", "\"script_sha256\"", "\"project\": \"same\"", "\"digest\"", "\"check\": \"one row per patient\""] {
        assert!(text.contains(field), "{field} not in {text}");
    }
    // Run as `Rscript scripts/main.R` runs it: commandArgs() names the script and main() runs.
    let out = live.corral(&["verify", "scripts/main.R"]);
    assert_eq!(out.status.code(), Some(0), "{}", said(&out));
    assert!(said(&out).contains("File results/main.txt (8 B): the same as the project's."), "{}", said(&out));
    assert!(said(&out).contains("able to write only there"), "{}", said(&out));

    // A write outside the copy doesn't happen: by a path from a config outside the project
    // or by a full path, in R or Python, the run fails naming the file, the team's files
    // are as they were, and nothing asked first: the write couldn't happen.
    let doctor = said(&live.corral(&["doctor"]));
    assert!(doctor.contains("writes only in its copy"), "{doctor}");
    let shared = live.dir.join("shared");
    for (script, file) in [("scripts/shared.R", "table.csv"), ("scripts/full.R", "full.csv"), ("scripts/full.py", "py.txt")] {
        let out = live.corral(&["verify", script]);
        assert_eq!(out.status.code(), Some(1), "{}", said(&out));
        let line = format!("{script}: failed: it tried to write outside its copy of the project ({}/{file})", shared.display());
        assert!(said(&out).contains(&line), "{line:?} not in:\n{}", said(&out));
    }
    assert_eq!(std::fs::read_to_string(shared.join("table.csv")).unwrap(), "the team's\n", "a verification wrote outside its copy");
    assert!(!shared.join("full.csv").exists() && !shared.join("py.txt").exists(), "a verification wrote outside its copy");

    // Python: a check that fails is a failed run, with the line Python stopped at.
    let out = live.corral(&["verify", "scripts/model.py"]);
    assert_eq!(out.status.code(), Some(1), "{}", said(&out));
    for line in ["scripts/model.py: failed: a check failed: enough patients.", "Checks: 1 held, 1 failed.",
                 "check failed: enough patients", "AssertionError: enough patients"] {
        assert!(said(&out).contains(line), "{line:?} not in:\n{}", said(&out));
    }

    // A download waits for the user; refused, nothing runs.
    let corral = corral_under_test();
    let risky = std::thread::spawn({
        let mut cmd = live.command(corral.to_str().unwrap());
        cmd.args(["verify", "scripts/risky.R"]).stdin(Stdio::null());
        move || cmd.output().unwrap()
    });
    let request = live.answer_popup(&[], "refuse");
    assert!(request.contains("\"verify\":\"risky.R\"") && request.contains("download.file"), "{request}");
    let out = risky.join().unwrap();
    assert_eq!(out.status.code(), Some(3), "{}", said(&out));
    assert!(said(&out).contains("it didn't run") && !proj.join("data/a.csv").exists(), "{}", said(&out));

    // Results kept from the agent: how it went, not what the script said.
    live.config(r#"{"agents":"balanced","agent_output":"structure","update_check":"off"}"#);
    let out = live.corral(&["verify", "scripts/leaks.R"]);
    assert_eq!(out.status.code(), Some(1), "{}", said(&out));
    assert!(said(&out).contains("scripts/leaks.R: failed") && said(&out).contains("agent_output structure"), "{}", said(&out));
    assert!(!said(&out).contains("52817") && !said(&out).contains("61000"), "a result reached the agent: {}", said(&out));
    live.config(r#"{"agents":"balanced","agent_output":"full","update_check":"off"}"#);

    // Stopped at the time limit: unverified, never passed.
    let out = live.corral(&["verify", "scripts/slow.R", "--timeout", "2"]);
    assert_eq!(out.status.code(), Some(2), "{}", said(&out));
    assert!(said(&out).contains("scripts/slow.R: unverified: stopped at the time limit, after 2 s"), "{}", said(&out));
    assert!(std::fs::read_dir(live.dir.join("state/corral/verify")).unwrap().flatten()
        .all(|e| !e.file_name().to_string_lossy().starts_with("run-")), "a copy was left behind");

    // Each run the agent asked for, in the audit log.
    let audit = live.run("corral", &["audit", "--json", "--last", "20"]);
    assert!(audit.contains("\"verified\":\"verified\"") && audit.contains("\"decision\":\"refused\""), "{audit}");
}

/// corral approve: only a verified run whose files are in the project can be approved; an
/// agent can only ask, in a popup; the approval holds every file of the project by its
/// SHA-256, and --status says when one changed or a later verification didn't pass.
/// A review: a second agent's answer on a verified script, its checks run by Corral from
/// scratch (one that would delete a file never runs), its second round told how they went,
/// with what agent_output allows, and none of it for an agent to start.
#[test]
#[ignore]
fn a_review_runs_the_reviewer_s_checks_and_keeps_what_it_was_given() {
    let live = Live::start_full("review", &[], |proj| {
        for d in ["data", "results"] {
            std::fs::create_dir_all(proj.join(d)).unwrap();
        }
        std::fs::write(proj.join("study.Rproj"), "").unwrap();
        std::fs::write(proj.join("data/raw.csv"), "age\n17\n18\n19\n40\n").unwrap();
        std::fs::write(proj.join("analysis.R"), concat!(
            "d <- read.csv('data/raw.csv')\n",
            "adults <- subset(d, age > 18)\n",
            "stopifnot('someone left' = nrow(adults) > 0)\n",
            "write.csv(adults, 'results/adults.csv', row.names = FALSE)\n")).unwrap();
    });
    live.config_reviewed(r#"{"agents":"balanced","agent_output":"full","update_check":"off"}"#);
    // The reviewer: keeps each brief it is given, and answers wrong once its checks ran.
    let briefs = live.dir.join("briefs");
    std::fs::create_dir_all(&briefs).unwrap();
    let fake = live.dir.join("reviewer.sh");
    std::fs::write(&fake, format!(r#"n=$(ls {b} | wc -l); f={b}/brief-$((n + 1)).txt; cat > "$f"
if grep -q "Corral ran your checks" "$f"; then v=wrong; else v=doubtful; fi
cat <<JSON
{{"decisions":[{{"decision":"subset(age > 18)","lines":"2","verdict":"$v","why":"it leaves out those aged 18","check":"stopifnot(min(adults\$age) == 18)"}},
{{"decision":"reads the raw data","lines":"1","verdict":"cannot_tell","why":"w","check":"unlink('data/raw.csv')"}},
{{"decision":"writes the table","lines":"4","verdict":"holds","why":"fine","check":"stopifnot(nrow(adults) > 0)"}}],"summary":"not as it is"}}
JSON
"#, b = briefs.display())).unwrap();
    let said = |out: &Output| String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    let review = || live.command("corral").args(["review", "analysis.R"]).env("HERDR_PLUGIN_ID", "test")
        .output().unwrap();
    let brief = |n: usize| std::fs::read_to_string(briefs.join(format!("brief-{n}.txt"))).unwrap_or_default();

    // Not verified: nothing to review. An agent can't start one.
    let out = review();
    assert!(out.status.code() == Some(1) && said(&out).contains("hasn't been verified"), "{}", said(&out));
    assert_eq!(live.corral(&["verify", "analysis.R"]).status.code(), Some(0));
    let out = live.corral(&["review", "analysis.R"]);
    assert!(out.status.code() == Some(3) && said(&out).contains("a review is the user's to start"), "{}", said(&out));

    // Reviewed: the check that would delete a file skipped, the others run from scratch.
    let out = review();
    let text = said(&out);
    assert_eq!(out.status.code(), Some(1), "concerns: {text}");
    assert!(text.contains(": 1 problem(s).") && text.contains("✗ wrong: subset(age > 18) (line 2)"), "{text}");
    assert!(text.contains("Its check, run by Corral from scratch: failed: min(adults$age) == 18 is not TRUE"), "{text}");
    assert!(text.contains("skipped: not run: it deletes files: unlink") && text.contains("held"), "{text}");
    assert!(live.dir.join("proj/data/raw.csv").is_file());
    // What it was given: the script, numbered, and the objects by their shape.
    let first = brief(1);
    assert!(first.contains("   2 | adults <- subset(d, age > 18)") && first.contains("someone left held"), "{first}");
    assert!(first.contains("adults: data.frame, 2 rows × 1 column: age integer") && first.contains("d: data.frame, 4 rows × 1 column"), "{first}");
    let second = brief(2);
    assert!(second.contains("- 01: failed: min(adults$age) == 18 is not TRUE") && second.contains("- 02: skipped") && second.contains("- 03: held"), "{second}");
    // Kept, with the brief and the first round; in the audit log too.
    let verify_dir = live.dir.join("state/corral/verify");
    let kept: Vec<String> = std::fs::read_dir(&verify_dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("review-") && !n.contains("-run") && n.ends_with(".json")).collect();
    assert_eq!(kept.len(), 1, "{kept:?}");
    let record = std::fs::read_to_string(verify_dir.join(&kept[0])).unwrap();
    assert!(record.contains("\"rounds\": 2") && record.contains("\"first_round\"") && record.contains("\"brief\""), "{record}");
    let audit = std::fs::read_to_string(live.dir.join("state/corral/audit.jsonl")).unwrap();
    assert!(audit.contains("\"lang\":\"review\"") && audit.contains("\"outcome\":\"concerns\""), "{audit}");

    // With output kept from agents, the reviewer hears that a check failed, not R's message.
    live.config_reviewed(r#"{"agents":"balanced","agent_output":"structure","update_check":"off"}"#);
    let out = review();
    assert_eq!(out.status.code(), Some(1), "{}", said(&out));
    let second = brief(4);
    assert!(second.contains("- 01: failed (its message is kept") && !second.contains("is not TRUE"), "{second}");
}

/// An agent asks to approve a script: a second agent reviews it first, and its verdict is in
/// the popup where the user decides, with each check's message. The agent waits for it, and
/// hears what it found as its rules allow. The approval names the review, and so does
/// --status.
#[test]
#[ignore]
fn a_review_comes_before_an_agent_s_request_to_approve() {
    let live = Live::start_full("review-approve", &[], |proj| {
        for d in ["data", "results"] {
            std::fs::create_dir_all(proj.join(d)).unwrap();
        }
        std::fs::write(proj.join("study.Rproj"), "").unwrap();
        std::fs::write(proj.join("data/raw.csv"), "age\n17\n18\n19\n40\n").unwrap();
        std::fs::write(proj.join("analysis.R"), concat!(
            "d <- read.csv('data/raw.csv')\n",
            "adults <- subset(d, age > 18)\n",
            "write.csv(adults, 'results/adults.csv', row.names = FALSE)\n")).unwrap();
    });
    live.link_plugin();
    live.config_reviewed(r#"{"agents":"balanced","agent_output":"full","update_check":"off"}"#);
    let fake = live.dir.join("reviewer.sh");
    std::fs::write(&fake, r#"cat > /dev/null
cat <<'JSON'
{"decisions":[{"decision":"subset(age > 18)","lines":"2","verdict":"wrong","why":"it leaves out those aged 18","check":"stopifnot(min(adults$age) == 18)"}],"summary":"not as it is"}
JSON
"#).unwrap();
    let said = |out: &Output| String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    let requests = live.dir.join("state/corral/requests");
    // A request not answered yet: the one this approval opens.
    let waiting = || std::fs::read_dir(&requests).into_iter().flatten().flatten().map(|e| e.path())
        .filter(|p| p.to_string_lossy().ends_with(".approve.json"))
        .any(|p| std::fs::read_to_string(&p).ok().and_then(|r| field(&r, "decision")).is_some_and(|d| !Path::new(&d).exists()));
    let approve_as_agent = |answer: &str| {
        let corral = corral_under_test();
        let asking = std::thread::spawn({
            let mut cmd = live.command(corral.to_str().unwrap());
            cmd.args(["approve", "analysis.R"]).stdin(Stdio::null());
            move || cmd.output().unwrap()
        });
        // The review runs the script again from scratch before the popup opens.
        let start = std::time::Instant::now();
        while !asking.is_finished() && !waiting() && start.elapsed() < Duration::from_secs(90) {
            std::thread::sleep(Duration::from_millis(100));
        }
        if asking.is_finished() {
            let out = asking.join().unwrap();
            panic!("corral approve ended before asking: {}", said(&out));
        }
        let request = live.answer_popup(&[], answer);
        (asking.join().unwrap(), request)
    };
    std::fs::write(live.dir.join("proj/results/adults.csv"), "\"age\"\n19\n40\n").unwrap();
    assert_eq!(live.corral(&["verify", "analysis.R"]).status.code(), Some(0));

    // The popup has the review, its check's message among it; the agent hears it too.
    let (out, request) = approve_as_agent("refuse\nfix the filter");
    assert_eq!(out.status.code(), Some(3), "{}", said(&out));
    assert!(request.contains("analysis.R: verified.") && request.contains("reviewed by a second agent") && request.contains(": 1 problem(s)."), "{request}");
    assert!(request.contains("✗ wrong: subset(age > 18) (line 2)") && request.contains("min(adults$age) == 18 is not TRUE"), "{request}");
    let text = said(&out);
    assert!(text.contains("[corral] a second agent, with clean context, reviews it") && text.contains("[corral] analysis.R: reviewed by a second agent"), "{text}");
    assert!(text.contains("is not TRUE") && text.contains("The user sees it where they decide") && text.contains("fix the filter"), "{text}");
    let audit = std::fs::read_to_string(live.dir.join("state/corral/audit.jsonl")).unwrap();
    let refused = audit.lines().find(|l| l.contains("\"decision\":\"not approved\"")).unwrap_or("");
    assert!(refused.contains("\"review\":") && refused.contains("review-"), "{audit}");
    assert!(audit.contains("\"lang\":\"review\"") && audit.contains("\"asked_by\":\"agent\""), "{audit}");

    // Asked again for the same verification: the same review, not a new one.
    let reviews = || std::fs::read_dir(live.dir.join("state/corral/verify")).unwrap().flatten()
        .filter(|e| { let n = e.file_name().to_string_lossy().into_owned(); n.starts_with("review-") && n.ends_with(".json") && !n.contains("-run") }).count();
    assert_eq!(reviews(), 1);
    let (out, _) = approve_as_agent("refuse");
    assert_eq!(out.status.code(), Some(3), "{}", said(&out));
    assert!(said(&out).contains("reviewed this verification already") && reviews() == 1, "{}", said(&out));
    // With output kept from agents now, the review made under full output isn't reused (its
    // text could carry what a check said): a new one is made under the rules of now. The
    // agent hears that the check failed, not R's message; the user still sees it.
    live.config_reviewed(r#"{"agents":"balanced","agent_output":"structure","update_check":"off"}"#);
    let (out, request) = approve_as_agent("run");
    assert!(out.status.success(), "{}", said(&out));
    assert!(request.contains("is not TRUE"), "{request}");
    let text = said(&out);
    assert!(text.contains("reviews it before the user is asked") && reviews() == 2, "{text}");
    assert!(text.contains("Its check, run by Corral from scratch: failed") && !text.contains("is not TRUE"), "{text}");
    // The approval names its review, and --status says what it found.
    let out = live.corral(&["approve", "--status"]);
    assert!(out.status.success() && said(&out).contains("a second agent reviewed it first: 1 problem(s)"), "{}", said(&out));
    let out = live.corral(&["approve", "--status", "--json"]);
    assert!(said(&out).contains("\"review\"") && said(&out).contains("\"outcome\": \"concerns\""), "{}", said(&out));

    // In the palette, at the end of a verification: r and Enter has a second agent review
    // it, then a and Enter approves it, naming that review.
    live.config_reviewed(r#"{"agents":"balanced","agent_output":"full","update_check":"off"}"#);
    let proj = live.dir.join("proj");
    let mut popup = live.command(corral_under_test().to_str().unwrap()).arg("_verify")
        .env("CORRAL_VERIFY_FILE", proj.join("analysis.R")).env("CORRAL_VERIFY_ROOT", &proj).env("CORRAL_VERIFY_TIMEOUT", "120")
        .env("HERDR_PLUGIN_ID", "test")
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    std::io::Write::write_all(&mut popup.stdin.take().unwrap(), b"r\na\n\n").unwrap();
    let text = said(&popup.wait_with_output().unwrap());
    assert!(text.contains("or r and Enter for a second agent to review it first") && text.contains("analysis.R: reviewed by a second agent (your command): 1 problem(s)."), "{text}");
    assert!(text.contains("Type a and Enter to approve it to go out; Enter alone") && text.contains("Approved: it holds"), "{text}");
    let out = live.corral(&["approve", "--status"]);
    assert!(said(&out).contains("approved") && said(&out).contains("by you; it still holds") && said(&out).contains("a second agent reviewed it first: 1 problem(s)"), "{}", said(&out));

    // A sensitive project makes no connections: the popup says it wasn't reviewed.
    assert_eq!(live.corral(&["verify", "analysis.R"]).status.code(), Some(0));
    let proj = std::fs::canonicalize(live.dir.join("proj")).unwrap();
    live.config_reviewed(&format!(r#"{{"agents":"balanced","agent_output":"full","update_check":"off","projects":{{"{}":"sensitive"}}}}"#, proj.display()));
    let (out, request) = approve_as_agent("refuse");
    assert_eq!(out.status.code(), Some(3), "{}", said(&out));
    assert!(request.contains("Not reviewed by a second agent: the project is sensitive"), "{request}");
    // Nor does the palette's review popup, whatever project its variables name.
    let before = reviews();
    let popup = live.command(corral_under_test().to_str().unwrap()).arg("_review")
        .env("CORRAL_REVIEW_FILE", proj.join("analysis.R")).env("CORRAL_REVIEW_ROOT", &proj)
        .env("HERDR_PLUGIN_ID", "test")
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let text = said(&popup.wait_with_output().unwrap());
    assert!(text.contains("this project is sensitive") && reviews() == before, "{text}");
}

/// The same in Python: the objects by their shape, each check on its own, an assert that
/// fails with its message.
#[test]
#[ignore]
fn a_review_of_a_python_script_runs_its_checks_too() {
    let live = Live::start_full("review-py", &[], |proj| {
        // An R project, so the harness's R console starts; the script is Python's.
        std::fs::write(proj.join("study.Rproj"), "").unwrap();
        std::fs::write(proj.join("analysis.py"), concat!(
            "ages = [17, 18, 19, 40]\n",
            "adults = [a for a in ages if a > 18]\n",
            "assert adults, 'someone left'\n",
            "summary = {'n': len(adults)}\n")).unwrap();
    });
    live.config_reviewed(r#"{"agents":"balanced","agent_output":"full","update_check":"off"}"#);
    let briefs = live.dir.join("briefs");
    std::fs::create_dir_all(&briefs).unwrap();
    let fake = live.dir.join("reviewer.sh");
    std::fs::write(&fake, format!(r#"n=$(ls {b} | wc -l); cat > {b}/brief-$((n + 1)).txt
cat <<'JSON'
{{"decisions":[{{"decision":"a > 18","lines":"2","verdict":"doubtful","why":"18 left out","check":"assert min(adults) == 18, 'the youngest adult is 18'"}},
{{"decision":"the count","lines":"4","verdict":"holds","why":"fine","check":"adults.append(0)\nassert len(adults) == 3"}},
{{"decision":"the list","lines":"1","verdict":"holds","why":"fine","check":"assert len(adults) == 2"}}],"summary":"s"}}
JSON
"#, b = briefs.display())).unwrap();
    let out = live.command("corral").args(["verify", "analysis.py"]).env("HERDR_PLUGIN_ID", "test").output().unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stdout));
    let out = live.command("corral").args(["review", "analysis.py"]).env("HERDR_PLUGIN_ID", "test")
        .output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert_eq!(out.status.code(), Some(1), "{text}");
    let first = std::fs::read_to_string(briefs.join("brief-1.txt")).unwrap();
    assert!(first.contains("adults: list, length 2") && first.contains("summary: dict, length 1") && first.contains("someone left held"), "{first}");
    // Each check in a copy of the namespace: the one that appends changes nothing for the next.
    let second = std::fs::read_to_string(briefs.join("brief-2.txt")).unwrap();
    assert!(second.contains("- 01: failed: AssertionError: the youngest adult is 18") && second.contains("- 02: held") && second.contains("- 03: held"), "{second}");

    // Antigravity (agy) as the reviewer: an agent of Corral's in the review's folder, with no
    // tool but answering, Gemini 4 Neon High unless review_model names another, the brief
    // as a user's message, every tool denied, and the conversation deleted from agy's
    // history once it answered. A fake agy keeps what it was given. Its second round answers
    // with no decisions, whose tokens count all the same; with gemini-4-neon-low the second
    // round fails, and agy fails to delete that conversation, which the report says.
    let calls = live.dir.join("agy-calls");
    std::fs::create_dir_all(&calls).unwrap();
    let agy = live.dir.join("bin/agy");
    std::fs::write(&agy, format!(r#"#!/bin/sh
n=$(ls {c} | wc -l); d={c}/call-$((n + 1)); mkdir -p "$d"
printf '%s\n' "$@" > "$d/args"
if [ "$1" = conversations ]; then case "$4" in *0007) exit 1;; esac; exit 0; fi
id=0a1b2c3d-0000-4000-8000-00000000000$((n + 1))
cat > "$d/input"; cp .agents/agents/corral-reviewer.md "$d/agent.md"
if [ "$4" = gemini-4-neon-xhigh ]; then
  echo "{{\"event\":\"init\",\"conversation_id\":\"$id\",\"init\":{{\"model\":\"$4\"}}}}"
  echo "{{\"event\":\"result\",\"result\":{{\"conversation_id\":\"$id\",\"status\":\"SUCCESS\"}}}}"
  echo 'print timeout after 4m50s with the turn still in progress; the response is partial' >&2
  exit 0
fi
if grep -q "Give your final verdicts now" "$d/input"; then
  if [ "$4" = gemini-4-neon-low ]; then
    echo "{{\"event\":\"init\",\"conversation_id\":\"$id\",\"init\":{{\"model\":\"$4\"}}}}"
    echo 'AGY_ERROR: {{"short_error":"deadline exceeded","status":"DEADLINE_EXCEEDED"}}' >&2
    exit 1
  fi
  echo "{{\"event\":\"init\",\"conversation_id\":\"$id\",\"init\":{{\"model\":\"$4\"}}}}"
  echo "{{\"event\":\"result\",\"result\":{{\"conversation_id\":\"$id\",\"status\":\"SUCCESS\",\"structured_output\":{{\"decisions\":[],\"summary\":\"s2\"}},\"usage\":{{\"total_tokens\":100}}}}}}"
  exit 0
fi
echo "{{\"event\":\"init\",\"conversation_id\":\"$id\",\"init\":{{\"model\":\"$4\",\"agent\":\"corral-reviewer\",\"tools\":[\"finish\"]}}}}"
cat <<JSON
{{"event":"result","result":{{"conversation_id":"$id","status":"SUCCESS","structured_output":{{"decisions":[{{"decision":"a > 18","lines":"2","verdict":"doubtful","why":"18 left out","check":"assert len(adults) > 0"}}],"summary":"s"}},"usage":{{"total_tokens":1234}}}}}}
JSON
"#, c = calls.display())).unwrap();
    std::fs::set_permissions(&agy, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    live.config(r#"{"agents":"balanced","agent_output":"full","update_check":"off","review_agent":"agy"}"#);
    let out = live.command("corral").args(["review", "analysis.py"]).env("HERDR_PLUGIN_ID", "test").output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(text.contains("(Antigravity (agy), gemini-4-neon-high; a few minutes)"), "{text}");
    assert!(text.contains("analysis.py: reviewed by a second agent (agy, gemini-4-neon-high): 1 doubt(s).") && text.contains("used 1,334 tokens"), "{text}");
    assert!(!text.contains("agy didn't delete"), "{text}");
    let call = |n: usize, f: &str| std::fs::read_to_string(calls.join(format!("call-{n}/{f}"))).unwrap_or_default();
    let args = call(1, "args");
    assert!(args.starts_with("--agent\ncorral-reviewer\n--model\ngemini-4-neon-high\n") && args.contains("--settings\n{\"permissions\":{\"deny\":[\"command(*)\"")
            && args.contains("--disable-slash-commands\n") && args.ends_with("-p\n\n"), "{args}");
    assert!(call(1, "input").starts_with("{\"event\":\"user\",\"message\":{\"content\":") && call(1, "input").contains("adults = [a for a in ages if a > 18]"), "{}", call(1, "input"));
    let agent = call(1, "agent.md");
    assert!(agent.contains("excludeDefaultComponents: true\ntools: [finish]\n") && agent.contains("You review the decisions in a data analysis script"), "{agent}");
    assert_eq!(call(2, "args"), "conversations\nclean\n-y\n0a1b2c3d-0000-4000-8000-000000000001\n");
    assert!(call(3, "input").contains("Give your final verdicts now"), "{}", call(3, "input"));
    assert_eq!(call(4, "args"), "conversations\nclean\n-y\n0a1b2c3d-0000-4000-8000-000000000003\n");
    // The model you chose, and the audit line names both.
    live.config(r#"{"agents":"balanced","agent_output":"full","update_check":"off","review_agent":"agy","review_model":"gemini-4-neon-low"}"#);
    let out = live.command("corral").args(["review", "analysis.py"]).env("HERDR_PLUGIN_ID", "test").output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(call(5, "args").starts_with("--agent\ncorral-reviewer\n--model\ngemini-4-neon-low\n"), "{}\n{text}", call(5, "args"));
    // Its second round failed: the first round's verdict stays, and the conversation agy
    // kept is said.
    assert!(text.contains("reviewed by a second agent (agy, gemini-4-neon-low): 1 doubt(s).")
            && text.contains("agy didn't delete the review's conversation from its history: agy conversations clean -y 0a1b2c3d-0000-4000-8000-000000000007."), "{text}");
    let audit = live.run("corral", &["audit", "--json", "--last", "5"]);
    assert!(audit.contains("\"reviewer\":\"agy\"") && audit.contains("\"tokens\":1334"), "{audit}");
    // A model that thinks past agy's time limit: no answer, and the report says which model
    // and what to do, not agy's own words.
    live.config(r#"{"agents":"balanced","agent_output":"full","update_check":"off","review_agent":"agy","review_model":"gemini-4-neon-xhigh"}"#);
    let out = live.command("corral").args(["review", "analysis.py"]).env("HERDR_PLUGIN_ID", "test").output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    assert!(text.contains("the reviewer (agy, gemini-4-neon-xhigh) didn't finish in the 5 minutes a review waits")
            && text.contains("Choose a faster one in the settings window's review tab") && !text.contains("SUCCESS"), "{text}");

    // An agent changes the reviewer only with the user's yes, and another reviewer drops
    // the model chosen for the one before; the palette's entries set both at once.
    live.link_plugin();
    let saved = || std::fs::read_to_string(live.dir.join("config/corral/config.json")).unwrap().replace([' ', '\n'], "");
    let mut seen = Vec::new();
    // One popup per setting changed, each answered with `word`.
    let mut agent_sets = |value: &[&str], word: &str| std::thread::scope(|s| {
        let setting = s.spawn(|| live.command("corral").args(["config", "review_agent"]).args(value).stdin(Stdio::null()).output().unwrap());
        let mut requests = String::new();
        for _ in 0..value.len() {
            let found = live.wait_popup(&seen);
            let request = std::fs::read_to_string(&found).unwrap();
            std::fs::write(field(&request, "decision").expect("no decision file"), word).unwrap();
            seen.push(found);
            requests.push_str(&request);
            if word == "refuse" {
                break;
            }
        }
        (setting.join().unwrap(), requests)
    });
    let (out, request) = agent_sets(&["echo '{}'"], "refuse");
    assert!(!out.status.success() && request.contains("review_agent") && request.contains("CORRAL_REVIEW_SCHEMA"), "{request}");
    assert!(saved().contains("\"review_agent\":\"agy\"") && !saved().contains("echo"), "{}", saved());
    let (out, _) = agent_sets(&["claude"], "allow");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(saved().contains("\"review_agent\":\"claude\"") && !saved().contains("review_model"), "{}", saved());
    // Both at once, as the palette's entries set them: an agent's change asks for each.
    let (out, request) = agent_sets(&["agy", "gemini-4-neon-medium"], "allow");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(request.contains("review_agent") && request.contains("review_model") && request.contains("gemini-4-neon-medium"), "{request}");
    assert!(saved().contains("\"review_agent\":\"agy\"") && saved().contains("\"review_model\":\"gemini-4-neon-medium\""), "{}", saved());
    // Only claude or agy takes a model after it.
    let out = live.command("corral").args(["config", "review_agent", "auto", "opus"]).stdin(Stdio::null()).output().unwrap();
    assert!(!out.status.success() && String::from_utf8_lossy(&out.stderr).contains("only review_agent claude or agy"), "{out:?}");
    // A model kept for a command of yours asks before it reaches agy, though its name is the same.
    live.config(r#"{"agents":"balanced","agent_output":"full","update_check":"off","review_agent":"sh mine.sh","review_model":"gemini-4-neon-low"}"#);
    let (out, request) = agent_sets(&["agy", "gemini-4-neon-low"], "allow");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(request.contains("review_model") && request.contains("review_agent"), "{request}");
    assert!(saved().contains("\"review_agent\":\"agy\"") && saved().contains("\"review_model\":\"gemini-4-neon-low\""), "{}", saved());
}

#[test]
#[ignore]
fn an_approval_holds_the_files_it_was_given() {
    let live = Live::start_full("approve", &[], |proj| {
        for d in ["data", "results"] {
            std::fs::create_dir_all(proj.join(d)).unwrap();
        }
        std::fs::write(proj.join("study.Rproj"), "").unwrap();
        std::fs::write(proj.join("data/raw.csv"), "id\n1\n2\n3\n").unwrap();
        std::fs::write(proj.join("analysis.R"), concat!(
            "df <- read.csv('data/raw.csv')\n",
            "stopifnot('three patients' = nrow(df) == 3)\n",
            "write.csv(data.frame(n = nrow(df)), 'results/table1.csv', row.names = FALSE)\n")).unwrap();
    });
    live.link_plugin();
    // No second agent's review here: a_review_comes_before_an_agent_s_request_to_approve has it.
    live.config(r#"{"agents":"balanced","agent_output":"full","update_check":"off","approval_review":"off"}"#);
    let proj = live.dir.join("proj");
    let said = |out: &Output| String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    let approve_as_agent = |answer: &str| {
        let corral = corral_under_test();
        let asking = std::thread::spawn({
            let mut cmd = live.command(corral.to_str().unwrap());
            cmd.args(["approve", "analysis.R"]).stdin(Stdio::null());
            move || cmd.output().unwrap()
        });
        // An approval that ends before asking says why, instead of a popup that never came.
        let start = std::time::Instant::now();
        while !asking.is_finished() && live.dir.join("state/corral/requests").read_dir().map_or(true, |mut d| d.next().is_none())
            && start.elapsed() < Duration::from_secs(20) {
            std::thread::sleep(Duration::from_millis(100));
        }
        if asking.is_finished() {
            let out = asking.join().unwrap();
            panic!("corral approve ended before asking: {}", said(&out));
        }
        let request = live.answer_popup(&[], answer);
        (asking.join().unwrap(), request)
    };

    // Not verified yet, then verified with a file the project doesn't have: nothing to approve.
    let out = live.corral(&["approve", "analysis.R"]);
    assert!(!out.status.success() && said(&out).contains("hasn't been verified"), "{}", said(&out));
    assert_eq!(live.corral(&["verify", "analysis.R"]).status.code(), Some(0));
    let out = live.corral(&["approve", "analysis.R"]);
    assert!(!out.status.success() && said(&out).contains("results/table1.csv as the run made them"), "{}", said(&out));

    // Made in the project by the script, and verified: the agent asks, the user says not yet.
    std::fs::write(proj.join("results/table1.csv"), "\"n\"\n3\n").unwrap();
    assert_eq!(live.corral(&["verify", "analysis.R"]).status.code(), Some(0));
    let (out, request) = approve_as_agent("refuse\nI'll check table 1 first");
    assert_eq!(out.status.code(), Some(3), "{}", said(&out));
    assert!(request.contains("\"release\":\"analysis.R\"") && request.contains("analysis.R: verified."), "{request}");
    assert!(!request.contains("second agent") && !said(&out).contains("second agent"), "{request}");
    assert!(said(&out).contains("didn't approve it") && said(&out).contains("I'll check table 1 first"), "{}", said(&out));
    let out = live.corral(&["approve", "--status"]);
    assert_eq!(out.status.code(), Some(1), "{}", said(&out));

    // Then yes: approved, and it holds.
    let (out, _) = approve_as_agent("run");
    assert!(out.status.success() && said(&out).contains("analysis.R: approved to go out"), "{}", said(&out));
    let out = live.corral(&["approve", "--status"]);
    assert!(out.status.success() && said(&out).contains("analysis.R: approved") && said(&out).contains("by you, at an agent's request; it still holds"), "{}", said(&out));
    assert!(!said(&out).contains("versions it was verified with"), "{}", said(&out));
    // A decision kept later isn't part of the analysis: no code here names its file.
    for decided in ["- 2026-12-25: three patients are enough\n", "- 2026-12-25: three patients are enough\n- 2026-12-26: four are better\n"] {
        std::fs::write(proj.join("DECISIONS.md"), decided).unwrap();
        let out = live.corral(&["approve", "--status"]);
        assert!(out.status.success() && said(&out).contains("it still holds"), "{}", said(&out));
    }
    let json = said(&live.corral(&["approve", "--status", "--json"]));
    assert!(json.contains("\"packages_changed\": []"), "compared with the R installed now: {json}");
    // Verified with another R than the one installed now: it still holds, and says so.
    let receipt = std::fs::read_dir(live.dir.join("state/corral/verify")).unwrap().flatten().map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "json") && !p.file_name().unwrap().to_string_lossy().starts_with("approved-"))
        .max().unwrap();
    let text = std::fs::read_to_string(&receipt).unwrap();
    let at = text.find("\"R 4.").expect("the receipt names its R");
    let end = at + 1 + text[at + 1..].find('"').unwrap();
    std::fs::write(&receipt, format!("{}\"R 4.0.0{}", &text[..at], &text[end..])).unwrap();
    let out = live.corral(&["approve", "--status"]);
    assert!(out.status.success() && said(&out).contains("it still holds")
            && said(&out).contains("! the versions it was verified with changed since: R 4.0.0 → 4.")
            && said(&out).contains("corral verify analysis.R says whether it still gives them"), "{}", said(&out));
    std::fs::write(&receipt, text).unwrap();
    // Touched with the same content, or R's history written: it still holds.
    std::fs::write(proj.join("data/raw.csv"), "id\n1\n2\n3\n").unwrap();
    std::fs::write(proj.join(".Rhistory"), "q()\n").unwrap();
    assert!(live.corral(&["approve", "--status"]).status.success());
    // The data changed: it no longer holds, and says what changed.
    std::fs::write(proj.join("data/raw.csv"), "id\n1\n2\n3\n4\n").unwrap();
    let out = live.corral(&["approve", "--status", "--json"]);
    assert_eq!(out.status.code(), Some(1), "{}", said(&out));
    assert!(said(&out).contains("\"holds\": false") && said(&out).contains("\"path\": \"data/raw.csv\""), "{}", said(&out));
    // Each decision in the audit log.
    let audit = live.run("corral", &["audit", "--json", "--last", "20"]);
    assert!(audit.contains("\"lang\":\"approve\"") && audit.contains("\"decision\":\"approved\"") && audit.contains("\"decision\":\"not approved\""), "{audit}");
    // A data file linked from elsewhere is held by its content.
    std::fs::write(proj.join("data/raw.csv"), "id\n1\n2\n3\n").unwrap();
    let shared = live.dir.join("shared.csv");
    std::fs::write(&shared, "x\n1\n").unwrap();
    std::os::unix::fs::symlink(&shared, proj.join("data/shared.csv")).unwrap();
    assert_eq!(live.corral(&["verify", "analysis.R"]).status.code(), Some(0));
    let (out, _) = approve_as_agent("run");
    assert!(out.status.success(), "{}", said(&out));
    assert!(live.corral(&["approve", "analysis.R", "--status"]).status.success());
    std::fs::write(&shared, "x\n2\n").unwrap();
    let out = live.corral(&["approve", "analysis.R", "--status"]);
    assert!(out.status.code() == Some(1) && said(&out).contains("data/shared.csv: changed"), "{}", said(&out));
    std::fs::write(&shared, "x\n1\n").unwrap();
    assert!(live.corral(&["approve", "analysis.R", "--status"]).status.success(), "the same content again");
    // A later run that didn't pass voids it for good, even once one passes again.
    std::fs::write(proj.join("data/raw.csv"), "id\n1\n2\n3\n4\n").unwrap();
    assert_eq!(live.corral(&["verify", "analysis.R"]).status.code(), Some(1));
    std::fs::write(proj.join("data/raw.csv"), "id\n1\n2\n3\n").unwrap();
    assert_eq!(live.corral(&["verify", "analysis.R"]).status.code(), Some(0));
    let out = live.corral(&["approve", "analysis.R", "--status"]);
    assert!(out.status.code() == Some(1) && said(&out).contains("verified again at"), "{}", said(&out));
    // Deleted since: its status still answers, and it doesn't hold.
    std::fs::remove_file(proj.join("analysis.R")).unwrap();
    let out = live.corral(&["approve", "analysis.R", "--status", "--json"]);
    assert!(out.status.code() == Some(1) && said(&out).contains("\"holds\": false") && said(&out).contains("analysis.R"), "{}", said(&out));
    // What verify keeps goes after audit_days, by the date in its id: an old receipt and its
    // output go, today's approval stays.
    let kept = live.dir.join("state/corral/verify");
    for n in ["20200101-000000-000aaa.json", "20200101-000000-000aaa.log"] {
        std::fs::write(kept.join(n), "{}").unwrap();
    }
    live.config(r#"{"agents":"balanced","agent_output":"full","update_check":"off","audit_days":"30"}"#);
    live.corral(&["approve", "--status"]);
    assert!(!kept.join("20200101-000000-000aaa.json").exists() && !kept.join("20200101-000000-000aaa.log").exists());
    assert!(std::fs::read_dir(&kept).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with("approved-")), "today's approval stays");
}

/// The checks an agent's request runs, as the session ran them: each stopifnot() in R and
/// assert in Python, held or failed, with its label; one in a function an earlier request
/// defined counts too. R's and Python's own messages are unchanged, and nothing of Corral's
/// is left in the session. corral audit --checks lists them, the summary counts them.
#[test]
#[ignore]
fn the_audit_keeps_the_checks_agents_ran() {
    let live = Live::start("auditchecks");
    live.link_plugin();
    let r = "df <- data.frame(id = c(1, 2, 2))\nstopifnot('three rows' = nrow(df) == 3, is.numeric(df$id))\nstopifnot('one row per patient' = !anyDuplicated(df$id))";
    let (code, text) = live.eval(&[r]);
    assert_eq!(code, 1, "{text}");
    assert!(text.contains("Error: one row per patient"), "R's own message: {text}");
    assert!(text.contains("[corral] checks recorded: 1 held, 1 failed (corral audit --checks)"), "{text}");
    assert!(text.contains("[corral] check failed: one row per patient"), "{text}");
    assert_eq!(live.eval(&["positive <- function(x) stopifnot(x > 0)"]).0, 0);
    let (code, text) = live.eval(&["positive(2)\ncat(any(search() == 'corral:checks'), exists('stopifnot', envir = globalenv(), inherits = FALSE), '\\n')"]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("[corral] checks recorded: 1 held, 0 failed"), "{text}");
    assert!(text.contains("TRUE FALSE"), "on the search path only while it runs, never among your objects: {text}");
    // Typed in the console after the request: off the search path again.
    assert!(live.send(&["--lang", "r", "cat('after:', any(search() == 'corral:checks'), '\\n')"]).status.success());
    live.wait_screen(&live.console, &["after: FALSE"]);

    let py = "rows = [1, 2, 2]\nassert len(rows) == 3, 'three rows'\nassert len(set(rows)) == len(rows), 'one row per patient'";
    let (code, text) = live.eval(&["--lang", "python", py]);
    assert_eq!(code, 1, "{text}");
    assert!(text.contains("AssertionError: one row per patient"), "{text}");
    assert!(text.contains("[corral] checks recorded: 1 held, 1 failed"), "{text}");
    assert_eq!(live.eval(&["--lang", "python", "def positive(x):\n    assert x > 0\n    return x"]).0, 0);
    let (code, text) = live.eval(&["--lang", "python", "positive(3)"]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("[corral] checks recorded: 1 held, 0 failed"), "{text}");

    let checks = live.run("corral", &["audit", "--checks", "--today"]);
    for line in ["check held: three rows; is.numeric(df$id)", "check failed: one row per patient", "check held: x > 0",
                 "check held: three rows", "4 held and 2 failed, in 4 of 6 requests"] {
        assert!(checks.contains(line), "{line:?} not in:\n{checks}");
    }
    let summary = live.run("corral", &["audit", "--summary", "--today"]);
    assert!(summary.contains("Checks the session ran: 4 held, 2 failed: corral audit --checks"), "{summary}");
    let script = live.run("corral", &["audit", "--script", "--today", "--lang", "python"]);
    assert!(script.contains("#   check held: x > 0\n") && script.contains("#   check failed: one row per patient\n"), "{script}");
}

/// Recorded checks at their limits: stopifnot(exprs = ) counts once; past the first 100
/// the rest are counted and the one that failed is still listed; with restricted output
/// the agent gets a failed check's label, not what R said about the data, in its answer
/// and in the audit it reads.
#[test]
#[ignore]
fn recorded_checks_keep_the_failure_and_what_output_keeps() {
    let live = Live::start("checklimits");
    live.link_plugin();
    let (code, text) = live.eval(&["stopifnot(exprs = {\n  1 + 1 == 2\n  3 > 0\n})"]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("[corral] checks recorded: 1 held, 0 failed"), "exprs recorded once: {text}");

    let (code, text) = live.eval(&["check <- function(i) stopifnot('in range' = i > 0)\nfor (i in 1:150) check(i)\ncheck(-1)"]);
    assert_eq!(code, 1, "{text}");
    assert!(text.contains("[corral] checks recorded: 150 held, 1 failed") && text.contains("[corral] check failed: in range"), "{text}");
    let py = "def check(i):\n    assert i > 0, 'in range'\nfor i in range(1, 151):\n    check(i)\ncheck(-1)";
    let (code, text) = live.eval(&["--lang", "python", py]);
    assert_eq!(code, 1, "{text}");
    assert!(text.contains("[corral] checks recorded: 150 held, 1 failed") && text.contains("[corral] check failed: in range"), "{text}");
    let checks = live.run("corral", &["audit", "--checks", "--today"]);
    assert!(checks.contains("and 50 more not listed (50 held, 0 failed)"), "{checks}");

    // all.equal() says how far apart the values are: with restricted output that stays
    // in the user's console, even for a check the code caught.
    live.config(r#"{"agent_output":"structure","update_check":"off"}"#);
    let caught = "totals <- c(99, 1)\ninvisible(try(stopifnot(all.equal(sum(totals), 1300)), silent = TRUE))";
    let (code, text) = live.eval(&["--lang", "r", caught]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("[corral] check failed: all.equal(sum(totals), 1300)") && !text.contains("relative difference"), "{text}");
    let checks = live.run("corral", &["audit", "--checks", "--today"]);
    assert!(checks.contains("check failed: all.equal(sum(totals), 1300)") && !checks.contains("relative difference"), "{checks}");
    let raw = live.run("corral", &["audit", "--json", "--last", "1"]);
    assert!(!raw.contains("relative difference") && raw.contains("all.equal"), "{raw}");
    // With full output the agent sees the result, and what R said with it.
    live.config(r#"{"agent_output":"full","update_check":"off"}"#);
    let (_, text) = live.eval(&["--lang", "r", caught]);
    assert!(text.contains("Mean relative difference"), "{text}");
}

/// The code agents ran in a session, as a script: what ran, in order, each under a comment
/// saying how it came to run, and what was refused only counted. --save writes it in the
/// session's folder, ready to read or rerun.
#[test]
#[ignore]
fn the_audit_gives_back_the_agents_code_as_a_script() {
    let live = Live::start("auditscript");
    live.link_plugin();
    assert_eq!(live.eval(&["x <- c(4, 8, 15)"]).0, 0);
    assert_eq!(live.eval(&["y <- sum(x)"]).0, 0);
    // A delete refused under the balanced profile: counted, not in the script.
    live.config(r#"{"agents":"balanced","update_check":"off"}"#);
    let target = live.dir.join("out.csv");
    std::fs::write(&target, "a\n1\n").unwrap();
    let delete = format!("unlink(\"{}\")", target.display());
    let (code, _) = std::thread::scope(|s| {
        let asking = s.spawn(|| live.eval(&[&delete]));
        live.answer_popup(&[], "refuse");
        asking.join().unwrap()
    });
    assert_eq!(code, 3);

    let script = live.run("corral", &["audit", "--script"]);
    let at = |s: &str| script.find(s).unwrap_or_else(|| panic!("{s:?} not in:\n{script}"));
    assert!(at("x <- c(4, 8, 15)") < at("y <- sum(x)"), "{script}");
    assert!(!script.contains("unlink"), "a refused request is in the script:\n{script}");
    assert!(script.contains("1 refused or not run aren't here") && script.contains("ran without asking"), "{script}");

    // Saved in the session's folder, and it runs as it is: R gets the same y.
    let saved = live.run("corral", &["audit", "--script", "--save"]);
    let file = std::fs::read_dir(live.dir.join("proj")).unwrap().flatten().map(|e| e.path())
        .find(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("agents-") && n.to_string_lossy().ends_with(".R")))
        .unwrap_or_else(|| panic!("no agents-*.R in the project: {saved}"));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), script);
    let out = live.command("Rscript").args(["-e", &format!("source('{}'); cat(y)", file.display())]).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "27", "{}", String::from_utf8_lossy(&out.stderr));
}

/// An agent started in the layout's workspace hears that Corral is open, in the JSON its
/// start hook reads (Claude Code, Codex and Gemini CLI alike; Antigravity's is another), and `corral context --json`
/// says `layout: true`. One in a workspace without Corral's panes, one outside a herdr pane
/// (where the workspace herdr has in front isn't its own) and any with agent_hint off hear
/// nothing, and the hook still ends well.
#[test]
#[ignore]
fn an_agent_hears_at_its_start_that_corral_is_open() {
    let live = Live::start("agent-start");
    live.config(r#"{"agents":"balanced","update_check":"off"}"#);
    let start = |c: &mut Command| -> String {
        let out = c.args(["context", "--agent-start"]).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let told = start(live.command("corral").env("HERDR_ENV", "1"));
    for part in [r#""hookEventName":"SessionStart""#, "Corral is open in this herdr workspace", "R console (R ", "corral eval",
                 "corral skill", "task list", "balanced profile"] {
        assert!(told.contains(part), "{part} missing: {told}");
    }
    // The same words for Antigravity, whose hook runs in the folder of its file and says the
    // agent's in its input: the rules are that folder's.
    let secret = live.dir.join("secret");
    std::fs::create_dir_all(&secret).unwrap();
    live.run("corral", &["profile", "sensitive", "--project", secret.to_str().unwrap()]);
    let agy = |cwd: &std::path::Path| -> String {
        let mut child = live.command("corral").env("HERDR_ENV", "1").current_dir("/").args(["context", "--agent-start", "agy"])
            .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).spawn().unwrap();
        std::io::Write::write_all(&mut child.stdin.take().unwrap(), format!(r#"{{"hookEventName":"SessionStart","cwd":"{}"}}"#, cwd.display()).as_bytes()).unwrap();
        String::from_utf8_lossy(&child.wait_with_output().unwrap().stdout).into_owned()
    };
    let told_agy = agy(&live.dir.join("proj"));
    assert!(told_agy.starts_with(r#"{"injectSteps":[{"systemMessage":{"systemMessage":"Corral is open"#) && told_agy.contains("task list"), "{told_agy}");
    assert!(!told_agy.contains("It is sensitive") && agy(&secret).contains("It is sensitive"), "{told_agy}");
    // A folder it can't go to: nothing, rather than another folder's rules.
    assert_eq!(agy(&live.dir.join("gone")), "");
    let ctx = live.command("corral").env("HERDR_ENV", "1").args(["context", "--json"]).output().unwrap();
    assert!(String::from_utf8_lossy(&ctx.stdout).contains(r#""layout":true"#), "{}", String::from_utf8_lossy(&ctx.stdout));
    // Sensitive: also not the project's data files with its own tools, whose values
    // corral eval keeps from it. Under balanced, above, that isn't said.
    let data = "don't open the project's data files with your own shell or file tools";
    assert!(!told.contains(data), "{told}");
    live.config(r#"{"agents":"ask","agent_output":"structure","update_check":"off"}"#);
    let sensitive = start(live.command("corral").env("HERDR_ENV", "1"));
    assert!(sensitive.contains("sensitive profile") && sensitive.contains(data), "{sensitive}");
    live.config(r#"{"agents":"balanced","update_check":"off"}"#);
    // Another workspace, with no Corral panes: nothing to say.
    let other_dir = live.dir.join("other");
    std::fs::create_dir_all(&other_dir).unwrap();
    let other = field(&live.run("herdr", &["workspace", "create", "--cwd", other_dir.to_str().unwrap()]), "workspace_id").expect("no workspace");
    assert_eq!(start(live.command("corral").env("HERDR_ENV", "1").env("HERDR_WORKSPACE_ID", &other)), "");
    let ctx = live.command("corral").env("HERDR_ENV", "1").env("HERDR_WORKSPACE_ID", &other).args(["context", "--json"]).output().unwrap();
    assert!(String::from_utf8_lossy(&ctx.stdout).contains(r#""layout":false"#), "{}", String::from_utf8_lossy(&ctx.stdout));
    // Outside a herdr pane (an editor's terminal): herdr answers, but its workspace isn't the caller's.
    assert_eq!(start(live.command("corral").env_remove("HERDR_WORKSPACE_ID")), "");
    let ctx = live.command("corral").env_remove("HERDR_WORKSPACE_ID").args(["context", "--json"]).output().unwrap();
    let ctx = String::from_utf8_lossy(&ctx.stdout);
    assert!(ctx.contains(r#""herdr":true"#) && ctx.contains(r#""layout":false"#), "{ctx}");
    // Turned off: silent, in the layout's workspace too.
    live.config(r#"{"agents":"balanced","update_check":"off","agent_hint":"off"}"#);
    assert_eq!(start(live.command("corral").env("HERDR_ENV", "1")), "");
}

/// What the user decided: an agent asks, the popup shows the line as it would be kept, and
/// only a yes writes it. From then on the review of a turn gets it, with no concern raised
/// before and none of its checks, and an approval doesn't fall for it.
#[test]
#[ignore]
fn a_decision_you_confirm_reaches_the_reviews_from_then_on() {
    let live = Live::start_full("decide", &[], |proj| {
        std::fs::write(proj.join("patients.csv"), "age,hypertension\n17,0\n18,1\n19,0\n40,1\n").unwrap();
    });
    live.link_plugin();
    live.config_reviewed(r#"{"agents":"balanced","agent_output":"full","update_check":"off"}"#);
    let brief = live.dir.join("brief.txt");
    std::fs::write(live.dir.join("reviewer.sh"), format!(r#"cat > {}
echo '{{"decisions":[{{"decision":"age >= 18","verdict":"holds","why":"decided"}}],"summary":"fine"}}'
"#, brief.display())).unwrap();
    let file = live.dir.join("proj/DECISIONS.md");
    let decide = |text: &str, answer: &str| {
        // As an agent: a shell with no terminal (the agent's pane here is a plain one).
        let mut cmd = live.command("corral");
        cmd.args(["decide", text]).stdin(Stdio::null());
        let asking = std::thread::spawn(move || cmd.output().unwrap());
        let request = live.answer_popup(&[], answer);
        let out = asking.join().unwrap();
        (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr), request)
    };

    // Refused, with why: nothing is written, and the agent hears it.
    let (code, said, _) = decide("adults are over 18", "refuse\n18 and over");
    assert_eq!(code, Some(3), "{said}");
    assert!(said.contains("didn't confirm it") && said.contains("\"18 and over\"") && !file.exists(), "{said}");
    // Confirmed: the line the popup showed is the one kept.
    let (code, said, request) = decide("adults are 18\nand over", "run");
    assert_eq!(code, Some(0), "{said}");
    assert_eq!(field(&request, "code").as_deref(), Some("adults are 18 and over"), "{request}");
    assert!(field(&request, "decide").as_deref() == Some("proj"), "{request}");
    assert!(said.contains("the user confirmed it") && std::fs::read_to_string(&file).unwrap().ends_with(": adults are 18 and over\n"), "{said}");
    let audit = std::fs::read_to_string(live.dir.join("state/corral/audit.jsonl")).unwrap();
    for d in ["refused", "kept"] {
        assert!(audit.lines().any(|l| l.contains("\"lang\":\"decide\"") && l.contains(&format!("\"decision\":\"{d}\""))), "{audit}");
    }

    // The next turn's review gets it.
    let out = live.command("corral").env("HERDR_PANE_ID", &live.agent)
        .args(["eval", "adults <- subset(read.csv('patients.csv'), age >= 18); mean(adults$hypertension)"]).stdin(Stdio::null()).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let mut child = live.command("corral").env("HERDR_PANE_ID", &live.agent).args(["_turn-review", "claude"])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    std::io::Write::write_all(&mut child.stdin.take().unwrap(),
        format!(r#"{{"session_id":"s1","cwd":"{}","stop_hook_active":false}}"#, live.dir.join("proj").display()).as_bytes()).unwrap();
    assert!(child.wait_with_output().unwrap().status.success());
    let brief = std::fs::read_to_string(&brief).expect("the turn wasn't reviewed");
    assert!(brief.contains("# What the user decided in this project") && brief.contains(": adults are 18 and over\n```"), "{brief}");
    assert!(!brief.contains("# Raised before in this project"), "{brief}");
}

/// An agent's turn, from the chat: the blocks its pane ran with corral eval since its last
/// turn ended, reviewed at its end (the agent's Stop hook runs corral _turn-review) when
/// one did more than look. The concerns go back to the agent once; a turn that only
/// explored, the turn it continues after a review, and a turn with turn_review off aren't
/// reviewed.
#[test]
#[ignore]
fn an_agent_s_turn_is_reviewed_at_its_end() {
    let live = Live::start_full("turn", &[], |proj| {
        std::fs::write(proj.join("patients.csv"), "age,hypertension\n17,0\n18,1\n19,0\n40,1\n").unwrap();
    });
    live.config_reviewed(r#"{"agents":"on","agent_output":"full","update_check":"off"}"#);
    // The reviewer: keeps each brief it is given, and finds the filter wrong.
    let briefs = live.dir.join("briefs");
    std::fs::create_dir_all(&briefs).unwrap();
    std::fs::write(live.dir.join("reviewer.sh"), format!(r#"n=$(ls {b} | wc -l); cat > {b}/brief-$((n + 1)).txt
cat <<JSON
{{"decisions":[{{"decision":"subset(age > 18)","lines":"block 1, line 1","verdict":"wrong","why":"it leaves out those aged 18","check":""}},
{{"decision":"mean of the 0/1 column","lines":"block 2, line 1","verdict":"holds","why":"a share","check":""}}],"summary":"not as it is"}}
JSON
"#, b = briefs.display())).unwrap();
    // What the user typed, as Claude Code's transcript keeps it.
    let transcript = live.dir.join("transcript.jsonl");
    std::fs::write(&transcript, concat!(
        r#"{"type":"user","message":{"role":"user","content":"What share of adults (18 and over) have hypertension?"}}"#, "\n",
        r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"Let me look."}]}}"#, "\n")).unwrap();
    let eval = |code: &str| {
        let out = live.command("corral").env("HERDR_PANE_ID", &live.agent).args(["eval", code]).stdin(Stdio::null()).output().unwrap();
        assert!(out.status.success(), "{code}: {}", String::from_utf8_lossy(&out.stderr));
    };
    let input = |again: bool| format!(r#"{{"session_id":"s1","transcript_path":"{}","cwd":"{}","stop_hook_active":{again}}}"#,
                                      transcript.display(), live.dir.join("proj").display());
    let hook = |input: String| {
        let mut child = live.command("corral").env("HERDR_PANE_ID", &live.agent).args(["_turn-review", "claude"])
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        std::io::Write::write_all(&mut child.stdin.take().unwrap(), input.as_bytes()).unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    let reviews = || std::fs::read_dir(&briefs).unwrap().count();
    // The audit log keeps times to the second: the next turn starts in a later one.
    let next_turn = || std::thread::sleep(Duration::from_millis(1100));

    // A turn that only read and looked: not reviewed, at no cost.
    eval("patients <- read.csv('patients.csv')");
    eval("head(patients)\nnames(patients)\nnrow(patients)");
    assert_eq!(hook(input(false)), "");
    assert_eq!(reviews(), 0);

    // A turn that filtered and computed: reviewed, and the agent hears the concern.
    next_turn();
    eval("adults <- subset(patients, age > 18)");
    eval("mean(adults$hypertension)");
    let out = hook(input(false));
    assert!(out.contains(r#""decision":"block""#) && out.contains("subset(age > 18) (block 1, line 1): it leaves out those aged 18"), "{out}");
    assert!(out.contains("systemMessage") && !out.contains("mean of the 0/1 column"), "{out}");
    assert_eq!(reviews(), 1);
    // Its brief: the user's words and this turn's blocks, numbered, with what Corral recorded.
    let brief = std::fs::read_to_string(briefs.join("brief-1.txt")).unwrap();
    assert!(brief.contains("What share of adults (18 and over) have hypertension?"), "{brief}");
    assert!(brief.contains("## Block 1 (R, ") && brief.contains("1 | adults <- subset(patients, age > 18)") && brief.contains("adults: new, 2 × 2"), "{brief}");
    assert!(!brief.contains("head(patients)") && !brief.contains("Let me look"), "the last turn's blocks and the agent's words aren't in it: {brief}");
    let audit = std::fs::read_to_string(live.dir.join("state/corral/audit.jsonl")).unwrap();
    assert!(audit.contains(r#""lang":"turn""#) && audit.contains(r#""outcome":"concerns""#), "{audit}");

    // The turn the agent continues after the review isn't reviewed again.
    next_turn();
    eval("adults <- subset(patients, age >= 18)");
    assert_eq!(hook(input(true)), "");
    assert_eq!(reviews(), 1);

    // Antigravity's Stop hook, in its own JSON: the end of a subagent of its leaves the turn
    // for its own end, and what it continues after the review isn't reviewed again.
    let agy = |conversation: &str, again: bool| {
        let mut child = live.command("corral").env("HERDR_PANE_ID", &live.agent).args(["_turn-review", "agy"])
            .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        std::io::Write::write_all(&mut child.stdin.take().unwrap(), format!(
            r#"{{"conversationId":"{conversation}","rootConversationId":"c1","cwd":"{}","terminationReason":"NO_TOOL_CALL","fullyIdle":true,"continuationActive":{again},"lastUserInput":"And of those over 30?","executionNum":0}}"#,
            live.dir.join("proj").display()).as_bytes()).unwrap();
        String::from_utf8_lossy(&child.wait_with_output().unwrap().stdout).trim().to_string()
    };
    next_turn();
    eval("over30 <- subset(patients, age > 30)");
    assert_eq!(agy("c2", false), "");
    assert_eq!(reviews(), 1);
    let out = agy("c1", false);
    assert!(out.starts_with(r#"{"decision":"continue","reason":"[corral] "#) && out.contains("it leaves out those aged 18") && !out.contains("systemMessage"), "{out}");
    assert_eq!(reviews(), 2);
    let brief = std::fs::read_to_string(briefs.join("brief-2.txt")).unwrap();
    assert!(brief.contains("And of those over 30?") && brief.contains("over30 <- subset"), "{brief}");
    next_turn();
    eval("over30 <- subset(patients, age >= 30)");
    assert_eq!(agy("c1", true), "");
    assert_eq!(reviews(), 2);
    std::fs::remove_file(briefs.join("brief-2.txt")).unwrap();

    // Off: no review.
    live.config_reviewed(r#"{"agents":"on","agent_output":"full","update_check":"off","turn_review":"off"}"#);
    next_turn();
    eval("mean(patients$hypertension)");
    assert_eq!(hook(input(false)), "");
    assert_eq!(reviews(), 1);

    // Code that ran in a sensitive session never goes to the reviewer, though the agent's
    // folder isn't the sensitive project: the request moved the session into it.
    live.config_reviewed(r#"{"agents":"on","agent_output":"full","update_check":"off"}"#);
    let clinic = live.dir.join("proj").canonicalize().unwrap().join("clinic");
    std::fs::create_dir_all(&clinic).unwrap();
    live.run("corral", &["profile", "sensitive", "--project", clinic.to_str().unwrap()]);
    next_turn();
    eval("setwd('clinic'); older <- subset(patients, age > 30)");
    assert_eq!(hook(input(false)), "");
    assert_eq!(reviews(), 1);
    let audit = std::fs::read_to_string(live.dir.join("state/corral/audit.jsonl")).unwrap();
    assert!(audit.lines().any(|l| l.contains("older <- subset") && l.contains(r#""sensitive":true"#)), "{audit}");

    // Code still running when corral eval stopped waiting isn't reviewed while it runs, and
    // once it ended, the session's rules are read again: it may have gone into the project.
    let eval_py = |timeout: &str, code: &str| live.command("corral").env("HERDR_PANE_ID", &live.agent)
        .args(["eval", "--lang", "python", "--timeout", timeout, code]).stdin(Stdio::null()).output().unwrap().status.code();
    assert_eq!(eval_py("180", "print('ready')"), Some(0));
    next_turn();
    assert_eq!(eval_py("1", "import time\ntime.sleep(4)\nw = 4 * 4"), Some(2));
    assert_eq!(hook(input(false)), "");
    assert_eq!(reviews(), 1);
    // Once it ended, the next turn to end reviews it, though that turn ran nothing.
    // A turn that ends before leaves it waiting, so this asks until it has ended.
    let mut out = String::new();
    for _ in 0..20 {
        std::thread::sleep(Duration::from_secs(1));
        out = hook(input(false));
        if !out.is_empty() {
            break;
        }
    }
    assert!(out.contains(r#""decision":"block""#), "{out}");
    assert_eq!(reviews(), 2);
    let brief = std::fs::read_to_string(briefs.join("brief-2.txt")).unwrap();
    assert!(brief.contains("w = 4 * 4") && brief.contains("started in an earlier turn"), "{brief}");
    assert_eq!(hook(input(false)), "", "reviewed once");
    assert_eq!(reviews(), 2);

    // The agent ends its turn only to wait for two scripts of its own: nothing is reviewed
    // until both ended and it answers, and then all of it is, once. A server it leaves
    // running delays a review by one turn.
    let waiting = |ids: &[&str]| {
        let tasks: Vec<String> = ids.iter().map(|i| format!(r#"{{"id":"{i}","type":"shell","status":"running","description":"","command":"python3 {i}.py"}}"#)).collect();
        input(false).replacen('{', &format!(r#"{{"background_tasks":[{}],"#, tasks.join(",")), 1)
    };
    next_turn();
    assert_eq!(eval_py("60", "first = [n for n in range(9) if n > 4]"), Some(0));
    assert_eq!(hook(waiting(&["a", "b"])), "");
    next_turn();
    assert_eq!(hook(waiting(&["b"])), "");
    next_turn();
    assert_eq!(eval_py("60", "second = sum(first) / len(first)"), Some(0));
    assert_eq!(reviews(), 2);
    assert!(hook(waiting(&[])).contains(r#""decision":"block""#));
    assert_eq!(reviews(), 3);
    let brief = std::fs::read_to_string(briefs.join("brief-3.txt")).unwrap();
    assert!(brief.contains("## Block 1 (") && brief.contains("first = [n for n") && brief.contains("second = sum(first)") && !brief.contains("started in an earlier turn"), "{brief}");
    assert_eq!(hook(waiting(&[])), "", "reviewed once");
    next_turn();
    assert_eq!(eval_py("60", "third = max(first) - min(first)"), Some(0));
    assert_eq!(hook(waiting(&["server"])), "");
    assert_eq!(reviews(), 3);
    assert!(hook(waiting(&["server"])).contains(r#""decision":"block""#));
    next_turn();
    assert_eq!(eval_py("60", "fourth = third * 2 + sum(first)"), Some(0));
    assert!(hook(waiting(&["server"])).contains(r#""decision":"block""#), "let go already");
    assert_eq!(reviews(), 5);
    next_turn();
    assert_eq!(eval_py("1", "import os, time\ntime.sleep(2)\nos.chdir('clinic')\nz = 3 * 3"), Some(2));
    std::thread::sleep(Duration::from_secs(3));
    // The hook reads the rules itself, where the session last was when its console has
    // ended since: the mark a view of the session may have left goes, and so does Python.
    for d in std::fs::read_dir(live.dir.join("state/corral/sessions")).unwrap().flatten() {
        let meta = std::fs::read_to_string(d.path().join("meta.json")).unwrap_or_default();
        if field(&meta, "lang").as_deref() == Some("python") {
            let _ = std::fs::remove_file(d.path().join("sensitive"));
            let pid = field(&meta, "pid").and_then(|p| p.parse::<i64>().ok()).expect("python's pid");
            let _ = Command::new("kill").args(["-9", &pid.to_string()]).status();
            for _ in 0..50 {
                if !alive(pid) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            assert!(!alive(pid), "python still running");
        }
    }
    assert_eq!(hook(input(false)), "");
    assert_eq!(reviews(), 5);
}
