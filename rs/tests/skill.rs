//! Corral's agent skill is text only: Markdown an agent reads, nothing it runs when it
//! loads the skill. Agent Skills can carry commands that run as the skill loads, before
//! the model reads it and without a permission prompt (in Claude Code, `!` followed by a
//! command in backquotes, or a code block fenced with "```!"), and scripts of their own.
//! Corral's has neither: what an agent does with Corral, it does by running `corral`
//! commands it can see, which go through its permissions and Corral's harness. CI keeps
//! it that way here.

use std::path::{Path, PathBuf};

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display())) {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files(&path, out);
        } else {
            out.push(path);
        }
    }
}

#[test]
fn the_skill_runs_nothing_when_it_loads() {
    let skill = Path::new(env!("CARGO_MANIFEST_DIR")).join("../skills/corral");
    let mut all = Vec::new();
    files(&skill, &mut all);
    assert!(all.iter().any(|p| p.ends_with("SKILL.md")), "no SKILL.md in {}", skill.display());
    for path in &all {
        // Markdown only: no scripts, nothing executable.
        assert!(path.extension().is_some_and(|e| e == "md"), "{} isn't Markdown", path.display());
        let mode = std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(path).unwrap().permissions());
        assert_eq!(mode & 0o111, 0, "{} is executable", path.display());
        let text = std::fs::read_to_string(path).unwrap();
        for (n, line) in text.lines().enumerate() {
            let at = format!("{}:{}", path.display(), n + 1);
            assert!(!line.contains("!`"), "{at} runs a command when the skill loads: {line}");
            assert!(!line.trim_start().starts_with("```!"), "{at} opens a block that runs when the skill loads: {line}");
        }
    }
}

/// What agents read before they load the skill: its frontmatter. The description fits the
/// Agent Skills limit (1,024 characters; agents may cut a longer one), stays a plain YAML
/// value (no ": " or " #", which would end it), and says how to find out that Corral is
/// open with a command, since an agent can't see herdr's variables in its own context.
#[test]
fn the_description_fits_and_names_a_check_an_agent_can_run() {
    let text = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../skills/corral/SKILL.md")).unwrap();
    let front = text.strip_prefix("---\n").and_then(|t| t.split_once("\n---\n")).map(|(f, _)| f).expect("frontmatter");
    let desc = front.lines().find_map(|l| l.strip_prefix("description: ")).expect("description");
    assert!(front.lines().any(|l| l == "name: corral"), "{front}");
    assert!(desc.chars().count() <= 1024, "description is {} characters", desc.chars().count());
    assert!(!desc.contains(": ") && !desc.contains(" #"), "description breaks as a plain YAML value: {desc}");
    assert!(desc.contains("corral context --json") && desc.contains("layout"), "description doesn't say how to check: {desc}");
}
