//! `corral decide` as it runs: what you decide goes in the project's DECISIONS.md, and an
//! agent, which can only ask, writes nothing when you can't be asked.

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

/// A home with a project in it, removed at the end.
struct Home(PathBuf);

impl Home {
    fn new(name: &str) -> Home {
        let dir = std::env::temp_dir().join(format!("corral-test-decide-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("study/analysis")).unwrap();
        std::fs::write(dir.join("study/study.Rproj"), "").unwrap();
        Home(std::fs::canonicalize(dir).unwrap())
    }

    /// As you, from the palette (herdr sets HERDR_PLUGIN_ID there), or as an agent: a shell
    /// with no terminal.
    fn decide(&self, you: bool, folder: &str, args: &[&str]) -> Output {
        let mut c = Command::new(env!("CARGO_BIN_EXE_corral"));
        c.arg("decide").args(args).env_clear().env("HOME", &self.0).env("PATH", self.0.join("bin")).env("CORRAL_LANG", "en")
            .current_dir(self.0.join(folder)).stdin(Stdio::null());
        if you {
            c.env("HERDR_PLUGIN_ID", "corral");
        }
        c.output().unwrap()
    }

    fn file(&self) -> PathBuf {
        self.0.join("study/DECISIONS.md")
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn text(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr)
}

fn log(home: &Path) -> String {
    std::fs::read_to_string(home.join(".local/state/corral/audit.jsonl")).unwrap_or_default()
}

#[test]
fn what_you_decide_goes_in_the_project_s_file() {
    let home = Home::new("you");
    let out = home.decide(true, "study/analysis", &[]);
    assert!(out.status.success() && text(&out).contains("No decisions kept in ~/study yet"), "{}", text(&out));
    assert!(!home.file().exists());

    // From a folder inside the project, in the project's own.
    let out = home.decide(true, "study/analysis", &["adults are 18 and over: the law's age"]);
    assert!(out.status.success() && text(&out).contains("Kept in ~/study/DECISIONS.md"), "{}", text(&out));
    let kept = std::fs::read_to_string(home.file()).unwrap();
    assert!(kept.starts_with("# Decisions\n") && kept.ends_with(": adults are 18 and over: the law's age\n"), "{kept}");

    // Once: the latest again changes nothing.
    let out = home.decide(true, "study", &["adults are 18 and over: the law's age"]);
    assert!(out.status.success() && text(&out).contains("already has it"), "{}", text(&out));
    assert_eq!(std::fs::read_to_string(home.file()).unwrap(), kept);
    // Back to it after another: it goes in again, since the last one holds.
    for text in ["adults are 20 and over", "adults are 18 and over: the law's age"] {
        assert!(home.decide(true, "study", &[text]).status.success());
    }
    let kept = std::fs::read_to_string(home.file()).unwrap();
    assert!(kept.matches("the law's age").count() == 2 && kept.ends_with(": adults are 18 and over: the law's age\n"), "{kept}");

    let out = home.decide(true, "study", &[]);
    assert!(text(&out).contains("~/study/DECISIONS.md") && text(&out).contains("the law's age"), "{}", text(&out));
    let log = log(&home.0);
    assert!(log.contains("\"lang\":\"decide\"") && log.contains("\"decision\":\"kept\"") && log.contains("\"asked_by\":\"you\""), "{log}");
}

#[test]
fn an_agent_writes_nothing_when_you_cant_be_asked() {
    let home = Home::new("agent");
    let out = home.decide(false, "study", &["the trend uses 8 services"]);
    assert_eq!(out.status.code(), Some(3), "{}", text(&out));
    assert!(text(&out).contains("[corral] couldn't ask the user") && text(&out).contains("wasn't kept"), "{}", text(&out));
    assert!(!home.file().exists());
    assert!(log(&home.0).contains("\"decision\":\"not asked\""), "{}", log(&home.0));
}

/// A yes that couldn't be written is in the log as such.
#[test]
fn a_decision_that_couldnt_be_written_is_logged() {
    let home = Home::new("unwritable");
    std::fs::write(home.file(), [0xff, 0xfe, b'\n']).unwrap();
    let out = home.decide(true, "study", &["adults are 18 and over"]);
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    let log = log(&home.0);
    assert!(log.contains("\"decision\":\"not kept\"") && !log.contains("\"decision\":\"kept\""), "{log}");
}

#[test]
fn your_home_folder_isnt_a_project() {
    let home = Home::new("home");
    for args in [&["x"][..], &["x", "--root", "."][..]] {
        let out = home.decide(true, ".", args);
        assert_eq!(out.status.code(), Some(1), "{}", text(&out));
        assert!(text(&out).contains("isn't a project's folder"), "{}", text(&out));
    }
    assert!(!home.0.join("DECISIONS.md").exists());
}
