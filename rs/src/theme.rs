//! One palette for every Corral window, taken from herdr's theme, and
//! `corral theme` / `corral config`.
//!
//! herdr is the source of truth: its `[theme] name` picks a base palette and its
//! `[theme.custom]` colours override it. Corral's own themes (`corral config theme
//! dark-2026`) take over until another theme is chosen in herdr. From the palette
//! Corral writes ~/.config/corral/palette.json (the terminal viewers, VisiData
//! and Mirador read it) and ~/.config/fresh/themes/corral.json (the editor; its
//! background is left to the terminal). herdr does not publish its theme colours,
//! so the base palettes below follow each theme's published colours.

use crate::i18n::tr;
use crate::env;
use crate::json::{self, obj, Value};
use crate::toml;
use std::path::PathBuf;
use std::process::Command;
use std::time::UNIX_EPOCH;

const KEYS: [&str; 16] = ["bg", "surface", "raised", "selection", "border", "text", "muted", "dim", "accent", "green",
                          "yellow", "red", "blue", "violet", "orange", "cyan"];

/// bg: page background (Mirador); surface: bars, menus; raised: current line, hover;
/// selection; border; text; muted; dim; accent; then the named colours (order of KEYS).
const PALETTES: &[(&str, [&str; 16])] = &[
    ("vesper", ["#101010", "#161616", "#1c1c1c", "#343434", "#282828", "#ffffff", "#a0a0a0", "#5c5c5c", "#ffc799",
                "#99ffe4", "#ffc799", "#ff8080", "#a0a0a0", "#a0a0a0", "#ffc799", "#99ffe4"]),
    ("dracula", ["#282a36", "#21222c", "#343746", "#44475a", "#343746", "#f8f8f2", "#bfbfbf", "#6272a4", "#bd93f9",
                 "#50fa7b", "#f1fa8c", "#ff5555", "#8be9fd", "#ff79c6", "#ffb86c", "#8be9fd"]),
    ("catppuccin", ["#1e1e2e", "#181825", "#313244", "#45475a", "#313244", "#cdd6f4", "#a6adc8", "#6c7086", "#f5c2e7",
                    "#a6e3a1", "#f9e2af", "#f38ba8", "#89b4fa", "#cba6f7", "#fab387", "#94e2d5"]),
    ("tokyo-night", ["#1a1b26", "#16161e", "#292e42", "#33467c", "#29293a", "#c0caf5", "#a9b1d6", "#565f89", "#7aa2f7",
                     "#9ece6a", "#e0af68", "#f7768e", "#7aa2f7", "#bb9af7", "#ff9e64", "#7dcfff"]),
    ("nord", ["#2e3440", "#272c36", "#3b4252", "#434c5e", "#3b4252", "#eceff4", "#d8dee9", "#616e88", "#88c0d0",
              "#a3be8c", "#ebcb8b", "#bf616a", "#81a1c1", "#b48ead", "#d08770", "#8fbcbb"]),
    ("gruvbox", ["#282828", "#1d2021", "#3c3836", "#504945", "#3c3836", "#ebdbb2", "#bdae93", "#7c6f64", "#fe8019",
                 "#b8bb26", "#fabd2f", "#fb4934", "#83a598", "#d3869b", "#fe8019", "#8ec07c"]),
    ("one-dark", ["#282c34", "#21252b", "#2c313a", "#3e4451", "#3e4451", "#abb2bf", "#9da5b4", "#5c6370", "#61afef",
                  "#98c379", "#e5c07b", "#e06c75", "#61afef", "#c678dd", "#d19a66", "#56b6c2"]),
    ("solarized", ["#002b36", "#00212b", "#073642", "#0a4a5c", "#073642", "#93a1a1", "#839496", "#586e75", "#b58900",
                   "#859900", "#b58900", "#dc322f", "#268bd2", "#6c71c4", "#cb4b16", "#2aa198"]),
    ("kanagawa", ["#1f1f28", "#16161d", "#2a2a37", "#2d4f67", "#2a2a37", "#dcd7ba", "#c8c093", "#727169", "#7e9cd8",
                  "#98bb6c", "#e6c384", "#ff5d62", "#7e9cd8", "#957fb8", "#ffa066", "#7aa89f"]),
    ("rose-pine", ["#191724", "#1f1d2e", "#26233a", "#403d52", "#26233a", "#e0def4", "#908caa", "#6e6a86", "#ebbcba",
                   "#9ccfd8", "#f6c177", "#eb6f92", "#31748f", "#c4a7e7", "#ebbcba", "#9ccfd8"]),
];

const DEFAULT_THEME: &str = "catppuccin"; // herdr's own default

/// Corral's own themes: the palette (KEYS order), extra keys (syn_* are the
/// editor's syntax colours), and herdr's side ([theme.custom] that dresses herdr to match).
struct Own {
    name: &'static str,
    colours: [&'static str; 16],
    extra: &'static [(&'static str, &'static str)],
    herdr: &'static [(&'static str, &'static str)],
}

const OWN_THEMES: &[Own] = &[Own {
    // VS Code "Dark 2026" (theme-defaults/themes/2026-dark.json), as in Positron.
    name: "dark-2026",
    colours: ["#121314", "#191a1b", "#242526", "#245c73", "#2a2b2c", "#bbbebf", "#8c8c8c", "#5f6264", "#3994bc",
              "#7ee787", "#cd9731", "#f44747", "#79c0ff", "#d2a8ff", "#ffa657", "#4ec9b0"],
    extra: &[("line_number", "#858889"), ("syn_keyword", "#ff7b72"), ("syn_string", "#a5d6ff"),
             ("syn_comment", "#8b949e"), ("syn_function", "#d2a8ff"), ("syn_type", "#ffa657"),
             ("syn_variable", "#c9d1d9"), ("syn_variable_builtin", "#79c0ff"), ("syn_constant", "#79c0ff"),
             ("syn_number", "#79c0ff"), ("syn_operator", "#d4d4d4"), ("syn_property", "#79c0ff"),
             ("syn_attribute", "#79c0ff")],
    herdr: &[("accent", "#3994bc"), ("panel_bg", "#121314"), ("sidebar_bg", "#191a1b"), ("surface_dim", "#191a1b"),
             ("active_row_bg", "#242526"), ("selection_bg", "#245c73"), ("surface0", "#202122"), ("surface1", "#2a2b2c"),
             ("overlay0", "#555555"), ("overlay1", "#858889"), ("text", "#bbbebf"), ("subtext0", "#8c8c8c"),
             ("mauve", "#d2a8ff"), ("green", "#7ee787"), ("yellow", "#cd9731"), ("red", "#f44747"), ("blue", "#79c0ff"),
             ("teal", "#4ec9b0"), ("peach", "#ffa657")],
}, Own {
    // Near black with neutral grays and a blue accent. The editor's syntax comes from the palette.
    name: "graphite",
    colours: ["#0e0e10", "#151517", "#2a2a2f", "#34343a", "#2a2a2f", "#ececee", "#a0a0a8", "#6b6b73", "#8eaffe",
              "#6fd08c", "#e6b450", "#e67276", "#8eaffe", "#a79bf0", "#d97757", "#4fb8a9"],
    extra: &[],
    herdr: &[("accent", "#8eaffe"), ("panel_bg", "#0e0e10"), ("sidebar_bg", "#151517"), ("surface_dim", "#151517"),
             ("active_row_bg", "#2a2a2f"), ("selection_bg", "#34343a"), ("surface0", "#1e1e21"), ("surface1", "#2a2a2f"),
             ("overlay0", "#6b6b73"), ("overlay1", "#9f9fa7"), ("text", "#ececee"), ("subtext0", "#a0a0a8"),
             ("mauve", "#a79bf0"), ("green", "#6fd08c"), ("yellow", "#e6b450"), ("red", "#e67276"), ("blue", "#8eaffe"),
             ("teal", "#4fb8a9"), ("peach", "#d97757")],
}, Own {
    // A darker sidebar beside blue-black panes, and softer colours.
    name: "ink",
    colours: ["#101217", "#08080c", "#212124", "#343840", "#282a2d", "#dee0e6", "#85888c", "#646569", "#93afd2",
              "#a7be92", "#ebc67f", "#f67361", "#77aaff", "#8c7df6", "#fe885f", "#1cab9b"],
    extra: &[],
    herdr: &[("accent", "#93afd2"), ("panel_bg", "#101217"), ("sidebar_bg", "#08080c"), ("surface_dim", "#08080c"),
             ("active_row_bg", "#212124"), ("selection_bg", "#343840"), ("surface0", "#1e1f23"), ("surface1", "#282a2d"),
             ("overlay0", "#646569"), ("overlay1", "#85888c"), ("text", "#dee0e6"), ("subtext0", "#85888c"),
             ("mauve", "#8c7df6"), ("green", "#a7be92"), ("yellow", "#ebc67f"), ("red", "#f67361"), ("blue", "#77aaff"),
             ("teal", "#1cab9b"), ("peach", "#fe885f")],
}, Own {
    // Moonlight II, by atomiks (github.com/atomiks/moonlight-vscode-theme, MIT), with the
    // blue, purple and cyan of its terminal palette. dim is between its two darker grays:
    // its line numbers' own (#444a73) is too faint for text.
    name: "moonlight",
    colours: ["#222436", "#1e2030", "#2f334d", "#40445f", "#2f334d", "#c8d3f5", "#828bb8", "#636da6", "#82aaff",
              "#c3e88d", "#ffc777", "#ff757f", "#82aaff", "#c099ff", "#ff966c", "#86e1fc"],
    extra: &[("syn_keyword", "#c099ff"), ("syn_string", "#c3e88d"), ("syn_comment", "#7a88cf"),
             ("syn_function", "#82aaff"), ("syn_type", "#ffc777"), ("syn_variable", "#c8d3f5"),
             ("syn_variable_builtin", "#ff757f"), ("syn_constant", "#ff98a4"), ("syn_number", "#ff966c"),
             ("syn_operator", "#86e1fc"), ("syn_property", "#a9b8e8"), ("syn_attribute", "#c099ff")],
    herdr: &[("accent", "#82aaff"), ("panel_bg", "#222436"), ("sidebar_bg", "#1e2030"), ("surface_dim", "#1e2030"),
             ("active_row_bg", "#2f334d"), ("selection_bg", "#40445f"), ("surface0", "#2f334d"), ("surface1", "#2f334d"),
             ("overlay0", "#636da6"), ("overlay1", "#828bb8"), ("text", "#c8d3f5"), ("subtext0", "#828bb8"),
             ("mauve", "#c099ff"), ("green", "#c3e88d"), ("yellow", "#ffc777"), ("red", "#ff757f"), ("blue", "#82aaff"),
             ("teal", "#86e1fc"), ("peach", "#ff966c")],
}, Own {
    // The colours of Neovim's default dark theme (NvimDark* and NvimLight* in its
    // highlight_group.c). It has no orange, so yellow stands for it, and dim is between
    // two of its grays: the darker one (#4f5258) is too faint for text.
    name: "nvim-dark",
    colours: ["#14161b", "#07080d", "#2c2e33", "#4f5258", "#2c2e33", "#e0e2ea", "#9b9ea4", "#6c6f76", "#a6dbff",
              "#b3f6c0", "#fce094", "#ffc0b9", "#a6dbff", "#ffcaff", "#fce094", "#8cf8f7"],
    extra: &[],
    herdr: &[("accent", "#a6dbff"), ("panel_bg", "#14161b"), ("sidebar_bg", "#07080d"), ("surface_dim", "#07080d"),
             ("active_row_bg", "#2c2e33"), ("selection_bg", "#4f5258"), ("surface0", "#2c2e33"), ("surface1", "#2c2e33"),
             ("overlay0", "#6c6f76"), ("overlay1", "#9b9ea4"), ("text", "#e0e2ea"), ("subtext0", "#9b9ea4"),
             ("mauve", "#ffcaff"), ("green", "#b3f6c0"), ("yellow", "#fce094"), ("red", "#ffc0b9"), ("blue", "#a6dbff"),
             ("teal", "#8cf8f7"), ("peach", "#fce094")],
}, Own {
    // SpaceGray's terminal palette, by ryentzer, with the grays and the orange of base16
    // Ocean, which it comes from. Its yellow is the accent: its blue is close to the
    // gray of the other panes' borders.
    name: "spacegray",
    colours: ["#20242d", "#16181e", "#2b303b", "#434d59", "#343d46", "#b3b8c3", "#8a919e", "#65737e", "#e5c179",
              "#87b379", "#e5c179", "#b04b57", "#7d8fa4", "#a47996", "#d08770", "#85a7a5"],
    extra: &[],
    herdr: &[("accent", "#e5c179"), ("panel_bg", "#20242d"), ("sidebar_bg", "#16181e"), ("surface_dim", "#16181e"),
             ("active_row_bg", "#2b303b"), ("selection_bg", "#434d59"), ("surface0", "#2b303b"), ("surface1", "#343d46"),
             ("overlay0", "#65737e"), ("overlay1", "#8a919e"), ("text", "#b3b8c3"), ("subtext0", "#8a919e"),
             ("mauve", "#a47996"), ("green", "#87b379"), ("yellow", "#e5c179"), ("red", "#b04b57"), ("blue", "#7d8fa4"),
             ("teal", "#85a7a5"), ("peach", "#d08770")],
}, Own {
    // Banana Blueberry's terminal palette, by ReagentX. It has no grays for an interface:
    // these are its background, lighter and darker. violet is its bright purple, since the
    // other one is close to its red, and orange its cursor's.
    name: "banana-blueberry",
    colours: ["#191323", "#120d1a", "#2a2238", "#3d3352", "#2f2740", "#cccccc", "#9a94a6", "#706980", "#22e8df",
              "#00bd9c", "#e6c62f", "#ff6b7f", "#22e8df", "#da70d6", "#e07d13", "#56b6c2"],
    extra: &[],
    herdr: &[("accent", "#22e8df"), ("panel_bg", "#191323"), ("sidebar_bg", "#120d1a"), ("surface_dim", "#120d1a"),
             ("active_row_bg", "#2a2238"), ("selection_bg", "#3d3352"), ("surface0", "#2a2238"), ("surface1", "#2f2740"),
             ("overlay0", "#706980"), ("overlay1", "#9a94a6"), ("text", "#cccccc"), ("subtext0", "#9a94a6"),
             ("mauve", "#da70d6"), ("green", "#00bd9c"), ("yellow", "#e6c62f"), ("red", "#ff6b7f"), ("blue", "#22e8df"),
             ("teal", "#56b6c2"), ("peach", "#e07d13")],
}, Own {
    // Neutral panes beside a darker sidebar, pastel syntax and a violet accent, which also
    // tints the current line and the selection. green is for states; strings have their own.
    name: "amethyst",
    colours: ["#171719", "#111113", "#252529", "#35354f", "#2f2f31", "#e0e0e4", "#a6a6aa", "#86868b", "#8a8cf2",
              "#46dc80", "#e9c282", "#ef7b84", "#93b6f7", "#dc8eb8", "#e8a984", "#7fd2c8"],
    extra: &[("current_line", "#20212c"), ("syn_keyword", "#dc8eb8"), ("syn_string", "#b3da8f"),
             ("syn_comment", "#86868b"), ("syn_function", "#93b6f7"), ("syn_type", "#e9c282"),
             ("syn_variable", "#e0e0e4"), ("syn_variable_builtin", "#e8a984"), ("syn_constant", "#e8a984"),
             ("syn_number", "#e8a984"), ("syn_operator", "#e0e0e4"), ("syn_property", "#7fd2c8"),
             ("syn_attribute", "#8a8cf2")],
    herdr: &[("accent", "#8a8cf2"), ("panel_bg", "#171719"), ("sidebar_bg", "#111113"), ("surface_dim", "#111113"),
             ("active_row_bg", "#252529"), ("selection_bg", "#35354f"), ("surface0", "#252529"), ("surface1", "#2f2f31"),
             ("overlay0", "#86868b"), ("overlay1", "#a6a6aa"), ("text", "#e0e0e4"), ("subtext0", "#a6a6aa"),
             ("mauve", "#dc8eb8"), ("green", "#46dc80"), ("yellow", "#e9c282"), ("red", "#ef7b84"), ("blue", "#93b6f7"),
             ("teal", "#7fd2c8"), ("peach", "#e8a984")],
}];

/// herdr [theme.custom] tokens -> palette keys, paired as dark-2026 pairs them above.
/// surface0 and overlay1 have no colour of their own in the palette.
const CUSTOM_TOKENS: &[(&str, &str)] = &[
    ("accent", "accent"), ("sidebar_bg", "surface"), ("active_row_bg", "raised"), ("selection_bg", "selection"),
    ("surface_dim", "surface"), ("panel_bg", "bg"), ("text", "text"), ("green", "green"), ("yellow", "yellow"),
    ("red", "red"), ("mauve", "violet"), ("peach", "orange"), ("blue", "blue"), ("teal", "cyan"),
    ("subtext0", "muted"), ("overlay0", "dim"), ("surface1", "border"),
];

pub fn config_home() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| env::home().join(".config"))
}

pub fn herdr_config() -> PathBuf {
    std::env::var_os("HERDR_CONFIG_PATH").map(PathBuf::from).unwrap_or_else(|| config_home().join("herdr/config.toml"))
}

pub fn palette_file() -> PathBuf {
    config_home().join("corral/palette.json")
}

pub fn corral_config_file() -> PathBuf {
    config_home().join("corral/config.json")
}

fn fresh_theme_file() -> PathBuf {
    config_home().join("fresh/themes/corral.json")
}

fn fresh_config() -> PathBuf {
    config_home().join("fresh/config.json")
}

fn own(name: &str) -> Option<&'static Own> {
    OWN_THEMES.iter().find(|t| t.name == name)
}

pub fn own_names() -> Vec<&'static str> {
    OWN_THEMES.iter().map(|t| t.name).collect()
}

/// (theme name, custom overrides) from herdr's config.toml.
pub fn herdr_theme() -> (String, Value) {
    let cfg = std::fs::read_to_string(herdr_config()).ok().and_then(|t| toml::parse(&t).ok()).unwrap_or_else(Value::obj);
    let theme = cfg.get("theme");
    let name = theme.get("name").str().filter(|n| !n.is_empty()).unwrap_or(DEFAULT_THEME).to_string();
    let custom = match theme.get("custom") {
        v @ Value::Obj(_) => v.clone(),
        _ => Value::obj(),
    };
    (name, custom)
}

pub(crate) fn write_config(cfg: &Value) {
    let _ = try_write_config(cfg);
}

/// As write_config, saying whether the settings were saved.
pub(crate) fn try_write_config(cfg: &Value) -> std::io::Result<()> {
    let path = corral_config_file();
    if let Some(d) = path.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    // Whole or not at all: a temporary copy moved into place, so a full disk never leaves
    // a cut-short config.json (which would lose the other settings, and the approvals).
    // The sensitive profile turns herdr's checks of herdr.dev off; any other, back on:
    // once the settings are saved, so herdr never follows ones that weren't.
    // Over settings that couldn't be read: their file is kept beside it, for you to
    // recover what was there, and agents stay at ask unless this very change sets them,
    // so saving another setting never loosens the rules. The mark is never saved.
    let mut cfg = cfg.clone();
    if env::config_unreadable(&cfg) {
        let (y, mo, d, h, mi, sec) = env::local_now();
        let _ = std::fs::copy(&path, path.with_extension(format!("json.unreadable-{y:04}{mo:02}{d:02}-{h:02}{mi:02}{sec:02}")));
        if cfg.get("agents").is_null() {
            cfg.set("agents", "ask".into());
        }
    }
    if let Value::Obj(fields) = &mut cfg {
        fields.retain(|(k, _)| k != env::UNREADABLE);
    }
    let cfg = &cfg;
    // Through a link to its target, so a config.json that links elsewhere stays a link.
    let target = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
    env::write_private(&target, cfg.to_json_pretty(1).trim_end().as_bytes())?;
    crate::profile::sync_herdr(cfg);
    Ok(())
}

/// The theme stored in config.json ("tema" and "tema_herdr" are the names from before).
fn stored(cfg: &Value) -> (Option<&str>, Option<&str>) {
    (cfg.get("theme").str().or_else(|| cfg.get("tema").str()),
     cfg.get("theme_herdr").str().or_else(|| cfg.get("tema_herdr").str()))
}

fn forget_theme(cfg: &mut Value) {
    for k in ["theme", "theme_herdr", "tema", "tema_herdr"] {
        cfg.remove(k);
    }
}

/// The Corral theme chosen with `corral config theme`, while it is still on:
/// choosing another theme in herdr afterwards turns it off (see follow_herdr).
pub fn own_theme() -> Option<&'static str> {
    let cfg = env::config();
    let (name, base) = stored(&cfg);
    let chosen = own(name?)?;
    match base {
        Some(base) if base != herdr_theme().0 => None,
        _ => Some(chosen.name),
    }
}

// ----------------------------------------------------------------------- herdr's [theme.custom]

/// Lines of the [theme.custom] table (with Corral's comment above it, if any).
fn custom_span(lines: &[String]) -> Option<(usize, usize)> {
    let mut start = lines.iter().position(|l| l.trim() == "[theme.custom]")?;
    let end = (start + 1..lines.len()).find(|&i| lines[i].trim_start().starts_with('[')).unwrap_or(lines.len());
    while start > 0 && (lines[start - 1].starts_with("# Corral") || lines[start - 1].starts_with("# VS Code \"Dark 2026\"")) {
        start -= 1;
    }
    Some((start, end))
}

/// Write herdr's config, only if herdr accepts it, and have herdr reload it.
pub fn write_herdr(text: &str) -> Result<(), String> {
    let path = herdr_config();
    let tmp = path.with_extension(format!("toml.corral-{}", std::process::id()));
    std::fs::write(&tmp, text).map_err(|e| format!("{}: {e}", tmp.display()))?;
    let check = herdr_bin().map(|bin| Command::new(bin).args(["config", "check"]).env("HERDR_CONFIG_PATH", &tmp).output());
    let ok = match check {
        Some(Ok(out)) => out.status.success(),
        _ => toml::parse(text).is_ok(), // no herdr to ask: at least it must read as TOML
    };
    if !ok {
        let _ = std::fs::remove_file(&tmp);
        return Err(tr("herdr would not accept the configuration; I left it as it was", "herdr no aceptaría la configuración; la dejé como estaba").into());
    }
    std::fs::rename(&tmp, &path).map_err(|e| format!("{}: {e}", path.display()))?;
    if let Some(bin) = herdr_bin() {
        let _ = Command::new(bin).args(["server", "reload-config"]).output(); // not running: it reads the file when it starts
    }
    Ok(())
}

fn herdr_bin() -> Option<PathBuf> {
    std::env::var_os("HERDR_BIN_PATH").map(PathBuf::from).or_else(|| env::which("herdr"))
}

/// Which own theme these [theme.custom] colours are (Corral wrote them), if any.
fn is_own_custom(custom: &Value) -> Option<&'static Own> {
    let Value::Obj(items) = custom else { return None };
    OWN_THEMES.iter().find(|t| {
        items.len() == t.herdr.len()
            && t.herdr.iter().all(|(k, v)| custom.get(k).str().map(|s| s.to_lowercase()) == Some(v.to_string()))
    })
}

fn herdr_lines() -> Vec<String> {
    std::fs::read_to_string(herdr_config()).unwrap_or_default().lines().map(String::from).collect()
}

/// Put the theme's colours in herdr's [theme.custom]. False when the user has
/// colours of their own there (they are left alone).
fn dress_herdr(theme: &Own) -> Result<bool, String> {
    let custom = herdr_theme().1;
    if !matches!(&custom, Value::Obj(i) if i.is_empty()) && is_own_custom(&custom).is_none() {
        return Ok(false);
    }
    let mut lines = herdr_lines();
    if let Some((a, b)) = custom_span(&lines) {
        lines.drain(a..b);
    }
    let head = match lines.iter().position(|l| l.trim() == "[theme]") {
        Some(h) => h,
        None => {
            lines.extend([String::new(), "[theme]".into()]);
            lines.len() - 1
        }
    };
    let mut end = (head + 1..lines.len()).find(|&i| lines[i].trim_start().starts_with('[')).unwrap_or(lines.len());
    while end > head + 1 && lines[end - 1].trim().is_empty() {
        end -= 1;
    }
    let mut block = vec![String::new(), format!("# Corral: theme {} (removed when you pick another theme in herdr)", theme.name),
                         "[theme.custom]".to_string()];
    block.extend(theme.herdr.iter().map(|(k, v)| format!("{k} = \"{v}\"")));
    block.push(String::new());
    lines.splice(end..end, block);
    write_herdr(&(lines.join("\n").trim_end_matches('\n').to_string() + "\n"))?;
    Ok(true)
}

/// Take Corral's colours out of herdr's [theme.custom] (never the user's own).
fn undress_herdr() -> Result<(), String> {
    if is_own_custom(&herdr_theme().1).is_none() {
        return Ok(());
    }
    let mut lines = herdr_lines();
    if let Some((a, b)) = custom_span(&lines) {
        lines.drain(a..b);
        write_herdr(&(lines.join("\n").trim_end_matches('\n').to_string() + "\n"))?;
    }
    Ok(())
}

/// `corral config theme`: an own theme for Corral and herdr, or None to follow
/// herdr. Returns whether herdr took the colours too.
fn choose(theme: Option<&'static Own>) -> Result<bool, String> {
    let mut cfg = env::config();
    let dressed = match theme {
        None => {
            undress_herdr()?;
            forget_theme(&mut cfg);
            false
        }
        Some(t) => {
            let dressed = dress_herdr(t)?;
            forget_theme(&mut cfg);
            cfg.set("theme", t.name.into());
            cfg.set("theme_herdr", herdr_theme().0.into());
            dressed
        }
    };
    write_config(&cfg);
    apply();
    Ok(dressed)
}

/// Another theme was chosen in herdr since the own theme went on: drop it.
fn follow_herdr() {
    let mut cfg = env::config();
    let (name, base) = stored(&cfg);
    let on = name.and_then(own).is_some();
    if on && base.is_some_and(|base| base != herdr_theme().0) {
        let _ = undress_herdr();
        forget_theme(&mut cfg);
        write_config(&cfg);
    }
}

fn is_hex(v: &str) -> bool {
    v.strip_prefix('#').is_some_and(|h| h.len() == 6 && h.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Put the colours of herdr's [theme.custom] over a base palette (only #rrggbb ones).
fn dress(p: &mut Value, custom: &Value) {
    for (token, key) in CUSTOM_TOKENS {
        if let Some(v) = custom.get(token).str().filter(|v| is_hex(v)) {
            p.set(key, v.to_lowercase().into());
        }
    }
}

/// The palette Corral uses: its own theme if one is chosen, else herdr's theme
/// with its custom colours applied.
pub fn palette() -> Value {
    let mut p = Value::obj();
    if let Some(t) = own_theme().and_then(own) {
        for (k, v) in KEYS.iter().zip(t.colours) {
            p.set(k, v.into());
        }
        for (k, v) in t.extra {
            p.set(k, (*v).into());
        }
        p.set("name", t.name.into());
        p.set("base", t.name.into());
        return p;
    }
    let (name, custom) = herdr_theme();
    let base = PALETTES.iter().find(|(n, _)| *n == name)
        // Light or unknown variants: their dark sibling, else herdr's default.
        .or_else(|| PALETTES.iter().find(|(n, _)| name.starts_with(n)))
        .or_else(|| PALETTES.iter().find(|(n, _)| *n == DEFAULT_THEME)).expect("default palette");
    for (k, v) in KEYS.iter().zip(base.1) {
        p.set(k, v.into());
    }
    dress(&mut p, &custom);
    p.set("name", name.as_str().into());
    p.set("base", base.0.into());
    p
}

pub fn rgb(hex: &str) -> [u8; 3] {
    let h = hex.trim_start_matches('#');
    let part = |i: usize| h.get(i..i + 2).and_then(|s| u8::from_str_radix(s, 16).ok()).unwrap_or(0);
    [part(0), part(2), part(4)]
}

/// Nearest xterm-256 colour index (for VisiData).
pub fn xterm256(hex: &str) -> u8 {
    let [r, g, b] = rgb(hex).map(i32::from);
    let steps = [0, 95, 135, 175, 215, 255];
    let nearest = |v: i32| (0..6).min_by_key(|&i| (steps[i] - v).abs()).unwrap_or(0);
    let ci = [nearest(r), nearest(g), nearest(b)];
    let cube = 16 + 36 * ci[0] + 6 * ci[1] + ci[2];
    let cube_rgb = [steps[ci[0]], steps[ci[1]], steps[ci[2]]];
    let gray_level = (((r + g + b) as f64 / 3.0 - 8.0) / 10.0).round().clamp(0.0, 23.0) as i32;
    let gray_rgb = [8 + 10 * gray_level; 3];
    let dist = |c: [i32; 3]| (c[0] - r).pow(2) + (c[1] - g).pow(2) + (c[2] - b).pow(2);
    if dist(cube_rgb) <= dist(gray_rgb) { cube as u8 } else { (232 + gray_level) as u8 }
}

/// A Fresh theme from the palette. Backgrounds of the text area stay "Default"
/// so the editor shows the terminal background, like every other herdr pane.
fn fresh_theme(p: &Value) -> Value {
    let c = |k: &str| -> Value {
        let hex = p.get(k).str().unwrap_or("#808080");
        Value::Arr(rgb(hex).iter().map(|v| Value::Num(*v as f64)).collect())
    };
    let d = || Value::Str("Default".into());
    let styled = |k: &str, m: &str| obj(vec![("color", c(k)), ("modifier", Value::Arr(vec![m.into()]))]);
    let vesper = p.get("base").str() == Some("vesper");
    let own_syntax: Vec<(String, Value)> = match p {
        Value::Obj(items) => items.iter().filter_map(|(k, v)| {
            let name = k.strip_prefix("syn_")?;
            v.str().map(|hex| (name.to_string(), Value::Arr(rgb(hex).iter().map(|x| Value::Num(*x as f64)).collect())))
        }).collect(),
        _ => Vec::new(),
    };
    let syntax = if !own_syntax.is_empty() {
        Value::Obj(own_syntax)
    } else {
        obj(vec![
            ("keyword", styled(if vesper { "muted" } else { "violet" }, "italic")),
            ("string", c("green")),
            ("comment", styled("dim", "italic")),
            ("function", c(if vesper { "accent" } else { "blue" })),
            ("type", c(if vesper { "text" } else { "yellow" })),
            ("variable", c("text")),
            ("variable_builtin", c("red")),
            ("constant", c("orange")),
            ("operator", c("muted")),
            ("number", c("orange")),
            ("property", c(if vesper { "text" } else { "cyan" })),
            ("attribute", styled("violet", "dim")),
        ])
    };
    let line_number = if p.get("line_number").str().is_some() { c("line_number") } else { c("dim") };
    let current_line = if p.get("current_line").str().is_some() { c("current_line") } else { c("raised") };
    let mut editor = obj(vec![
        ("bg", d()), ("fg", c("text")), ("cursor", c("accent")), ("inactive_cursor", c("dim")),
        ("selection_bg", c("selection")), ("current_line_bg", current_line), ("line_number_fg", line_number),
        ("line_number_bg", d()), ("current_line_number_fg", c("accent")), ("gutter_separator_fg", c("border")),
        ("diff_add_bg", c("raised")), ("diff_remove_bg", c("raised")), ("diff_add_highlight_bg", c("selection")),
        ("diff_remove_highlight_bg", c("selection")), ("diff_modify_bg", c("raised")),
        ("whitespace_indicator_fg", c("border")), ("whitespace_indicator_selected_fg", c("muted")),
        ("bracket_match_fg", c("accent")), ("ruler_bg", c("raised")),
    ]);
    for (i, k) in ["accent", "blue", "green", "violet", "yellow", "red"].iter().enumerate() {
        editor.set(&format!("indent_rainbow_{}", i + 1), c(k));
        editor.set(&format!("bracket_rainbow_{}", i + 1), c(k));
    }
    let ui_pairs: &[(&str, &str)] = &[
        ("tab_active_fg", "text"), ("tab_active_bg", "-"), ("tab_inactive_fg", "dim"), ("tab_inactive_bg", "-"),
        ("tab_separator_bg", "-"), ("tab_separator_fg", "border"), ("tab_close_hover_fg", "red"),
        ("tab_hover_bg", "raised"), ("tab_drop_zone_bg", "selection"), ("tab_drop_zone_border", "accent"),
        ("menu_bg", "-"), ("menu_fg", "muted"), ("menu_active_bg", "raised"), ("menu_active_fg", "text"),
        ("menu_dropdown_bg", "surface"), ("menu_dropdown_fg", "text"), ("menu_highlight_bg", "selection"),
        ("menu_highlight_fg", "text"), ("menu_border_fg", "border"), ("menu_separator_fg", "border"),
        ("menu_hover_bg", "raised"), ("menu_hover_fg", "text"), ("menu_disabled_fg", "dim"), ("menu_disabled_bg", "surface"),
        ("status_bar_fg", "muted"), ("status_bar_bg", "-"), ("status_separator_fg", "border"),
        ("status_separator_bg", "-"), ("status_palette_fg", "bg"), ("status_palette_bg", "accent"),
        ("status_error_indicator_fg", "bg"), ("status_error_indicator_bg", "red"),
        ("status_error_indicator_hover_fg", "bg"), ("status_error_indicator_hover_bg", "red"),
        ("status_warning_indicator_fg", "bg"), ("status_warning_indicator_bg", "yellow"),
        ("status_warning_indicator_hover_fg", "bg"), ("status_warning_indicator_hover_bg", "yellow"),
        ("prompt_fg", "text"), ("prompt_bg", "surface"), ("prompt_selection_fg", "bg"), ("prompt_selection_bg", "accent"),
        ("popup_border_fg", "border"), ("popup_bg", "surface"), ("popup_selection_bg", "selection"),
        ("popup_selection_fg", "text"), ("popup_text_fg", "text"), ("list_drop_target_bg", "selection"),
        ("text_input_selection_bg", "selection"), ("settings_selected_bg", "selection"),
        ("settings_selected_fg", "text"), ("suggestion_bg", "surface"), ("suggestion_selected_bg", "selection"),
        ("help_bg", "surface"), ("help_fg", "text"), ("help_key_fg", "accent"), ("help_separator_fg", "border"),
        ("help_indicator_fg", "bg"), ("help_indicator_bg", "accent"), ("inline_code_bg", "raised"),
        ("split_separator_fg", "border"), ("split_separator_hover_fg", "accent"),
        ("scrollbar_track_fg", "-"), ("scrollbar_thumb_fg", "border"), ("scrollbar_track_hover_fg", "raised"),
        ("scrollbar_thumb_hover_fg", "dim"), ("compose_margin_bg", "-"), ("blame_header_fg", "muted"),
        ("blame_header_bg", "surface"), ("semantic_highlight_bg", "raised"), ("tour_step_bg", "raised"),
        ("terminal_bg", "-"), ("terminal_fg", "-"),
        ("file_explorer_bg", "-"), ("file_explorer_fg", "muted"), ("file_explorer_directory_fg", "text"),
        ("file_explorer_border_fg", "border"), ("file_explorer_border_focused_fg", "accent"),
        ("file_explorer_indicator_fg", "dim"), ("file_explorer_pinned_bg", "raised"), ("file_status_added_fg", "green"),
    ];
    let ui = Value::Obj(ui_pairs.iter().map(|(k, v)| (k.to_string(), if *v == "-" { d() } else { c(v) })).collect());
    obj(vec![
        ("name", "corral".into()),
        ("editor", editor),
        ("ui", ui),
        ("search", obj(vec![("match_bg", c("selection")), ("match_fg", c("text")), ("current_match_bg", c("accent")),
                            ("current_match_fg", c("bg")), ("label_bg", c("accent")), ("label_fg", c("bg"))])),
        ("diagnostic", obj(vec![("error_fg", c("red")), ("error_bg", d()), ("warning_fg", c("yellow")), ("warning_bg", d()),
                                ("info_fg", c("blue")), ("info_bg", d()), ("hint_fg", c("dim")), ("hint_bg", d())])),
        ("syntax", syntax),
        ("chrome", obj(vec![("gutter_separator", false.into()), ("file_explorer_border", false.into()),
                            ("tab_separator", "▏".into()), ("status_bar_separator", "│".into())])),
    ])
}

/// Write the palette and the editor theme; point Fresh at it. Returns the palette.
pub fn apply() -> Value {
    follow_herdr();
    let mut p = palette();
    let x256 = match &p {
        Value::Obj(items) => Value::Obj(items.iter().filter_map(|(k, v)| {
            v.str().filter(|s| s.starts_with('#')).map(|s| (k.clone(), Value::Num(xterm256(s) as f64)))
        }).collect()),
        _ => Value::obj(),
    };
    p.set("x256", x256);
    p.set("source_mtime", Value::Num(sources_mtime()));
    env::write_json(&palette_file(), &p);
    let fresh = fresh_config();
    if fresh.parent().is_some_and(|d| d.exists()) {
        let _ = std::fs::create_dir_all(config_home().join("fresh/themes"));
        let _ = std::fs::write(fresh_theme_file(), fresh_theme(&p).to_json_pretty(1));
        if let Some(mut cfg) = std::fs::read_to_string(&fresh).ok().and_then(|t| json::parse(&t).ok()) {
            if matches!(cfg, Value::Obj(_)) && cfg.get("theme").str() != Some("corral") {
                cfg.set("theme", "corral".into());
                let _ = std::fs::write(&fresh, cfg.to_json_pretty(2));
            }
        }
    }
    p
}

fn mtime(path: &std::path::Path) -> Option<f64> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()?.duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs_f64())
}

/// When herdr's config (or Corral's theme choice) last changed.
pub fn sources_mtime() -> f64 {
    [herdr_config(), corral_config_file()].iter().filter_map(|f| mtime(f)).fold(0.0, f64::max)
}

fn theme_usage() -> &'static str {
    tr("usage: corral theme [--show]", "uso: corral theme [--show]")
}

/// `corral theme [--show]`.
pub fn cmd_theme(args: &[String]) -> Result<(), String> {
    if env::wants_help(args) {
        println!("{}", theme_usage());
        return Ok(());
    }
    if let Some(bad) = args.iter().find(|a| *a != "--show") {
        return Err(trf!("unknown option {bad}\n{}", "opción desconocida {bad}\n{}", theme_usage()));
    }
    let show = args.iter().any(|a| a == "--show");
    let p = if show { palette() } else { apply() };
    let name = p.get("name").str().unwrap_or("").to_string();
    let base = p.get("base").str().unwrap_or("").to_string();
    if own_theme().is_some() {
        println!("{}", trf!("Corral theme: {name} (corral config theme herdr goes back to herdr's)", "tema de Corral: {name} (corral config theme herdr vuelve al de herdr)"));
    } else {
        let custom = match herdr_theme().1 {
            Value::Obj(i) => i.len(),
            _ => 0,
        };
        let mut line = trf!("herdr theme: {name}", "tema de herdr: {name}");
        if base != name {
            line += &format!(" (base {base})");
        }
        if custom > 0 {
            line += &trf!(", with {custom} colors of your own", ", con {custom} colores propios");
        }
        println!("{line}");
    }
    if show {
        for k in ["accent", "text", "muted", "dim", "selection", "green", "yellow", "red"] {
            println!("  {k:<10} {}", p.get(k).str().unwrap_or(""));
        }
        return Ok(());
    }
    println!("{}: {}", tr("palette", "paleta"), palette_file().display());
    println!("{}", trf!("Fresh theme: {} (shows when the editor restarts)", "tema de Fresh: {} (se ve al reiniciar el editor)", fresh_theme_file().display()));
    Ok(())
}

fn config_usage() -> &'static str {
    tr("usage: corral config [KEY [VALUE]]   (the keys: corral-term.dev/docs/config.html)",
       "uso: corral config [CLAVE [VALOR]]   (las claves: corral-term.dev/docs/config.html)")
}

/// How much room each value of a harness setting gives agents; for the audit log,
/// how much of the record it keeps (fewer days, less record); for the approval notice,
/// whether you hear of a request that waits (off, it waits unseen until you look); for
/// the anonymous count, whether Corral sends it (on, it does); for the start hint,
/// whether agents hear that the session is there (off, they may work around it unseen).
fn harness_rank(key: &str, value: Option<&str>) -> Option<i64> {
    match key {
        "approval_notice" | "agent_hint" | "approval_review" | "turn_review" => Some(match value { Some("off") => 1, _ => 0 }),
        // On by name is consent to the weekly count even where the installer never
        // said it: more than the default.
        "telemetry" => Some(match value { Some("off") => 0, None => 1, _ => 2 }),
        "agents" => Some(match value { Some("off") => 0, Some("on") => 3, Some("balanced") | None => 2, _ => 1 }),
        "agent_output" => Some(match value { Some("structure") => 0, Some("review") => 1, _ => 2 }),
        "audit_days" => Some(match value {
            Some("forever") => i64::MIN,
            Some(d) => -d.trim().parse::<i64>().unwrap_or(crate::audit::KEEP_DAYS),
            None => -crate::audit::KEEP_DAYS,
        }),
        _ => None,
    }
}

/// The change gives agents more room, or keeps less of the record, or changes who reviews
/// a script before you approve it: (from, to).
fn loosens(cfg: &Value, key: &str, value: &str) -> Option<(String, String)> {
    let legacy = key == "agents" && cfg.get("agents").is_null() && crate::install::from_before_balanced();
    loosens_with(cfg, key, value, legacy)
}

/// loosens, told whether this is an installation from before balanced.
fn loosens_with(cfg: &Value, key: &str, value: &str, from_before_balanced: bool) -> Option<(String, String)> {
    let raw = cfg.get(key);
    // The copy of the audit log runs its command on every line, and what it gets is what
    // leaves the log: any change to either setting asks, whichever way it goes.
    if matches!(key, "audit_forward" | "audit_forward_content") {
        let default = if key == "audit_forward" { "off" } else { "line" };
        let current = raw.str().map(str::trim).filter(|v| !v.is_empty()).unwrap_or(default);
        return (current != value.trim()).then(|| (current.to_string(), value.to_string()));
    }
    // Any change of reviewer or of its model: one an agent chose could say anything, and
    // another reviewer sends the script elsewhere.
    if key == "review_agent" || key == "review_model" {
        let unset = if key == "review_agent" { "auto" } else { "default" };
        let current = raw.str().map(str::trim).filter(|v| !v.is_empty()).unwrap_or(unset);
        return (current != value.trim()).then(|| (current.to_string(), value.trim().to_string()));
    }
    // The agents rule as eval applies it: settings that can't be read, or no setting on
    // an installation from before balanced, count as ask.
    let current = if key == "agents" {
        Some(crate::eval::access_setting_with(cfg, from_before_balanced).to_string())
    } else {
        raw.str().map(String::from).or_else(|| raw.num().map(|n| format!("{n}"))).or_else(|| (!raw.is_null()).then(|| raw.to_json()))
    };
    let (before, after) = (harness_rank(key, current.as_deref())?, harness_rank(key, Some(value))?);
    let shown = current.unwrap_or_else(|| match key { "agents" => "balanced".into(), "agent_output" => "full".into(), "approval_notice" | "agent_hint" | "approval_review" | "turn_review" => "on".into(), "telemetry" => "default".into(), _ => "90".into() });
    (after > before).then(|| (shown, value.to_string()))
}

/// Who changes a setting. From the palette: the user. From a pane herdr sees an
/// agent in: the agent, even in a terminal of its own (some agents run their
/// commands in one). From a Corral console: code running in the session, which may be
/// an agent's request, so not the user at a terminal, even though the console has one.
/// Elsewhere, a terminal means the user typing, and a shell without one an agent. An
/// agent bent on it can still pass for the user (the security docs list how): this
/// stops the plain way, not a determined one.
pub(crate) fn by_the_user() -> bool {
    use std::io::IsTerminal;
    if std::env::var_os("HERDR_PLUGIN_ID").is_some() {
        return true;
    }
    if let Ok(pane) = std::env::var("HERDR_PANE_ID") {
        let info = crate::herdr::panes(None).ok().and_then(|ps| ps.into_iter().find(|p| crate::herdr::pane_id(p) == pane));
        if info.is_some_and(|p| not_the_users_terminal(&p)) {
            return false;
        }
    }
    std::io::stdin().is_terminal()
}

/// A pane whose commands aren't the user typing: one herdr sees an agent in, or a Corral
/// console, where what runs is the session's code (an agent's request among it).
fn not_the_users_terminal(pane: &Value) -> bool {
    pane.get("agent").str().is_some()
        || pane.get("label").str().is_some_and(|l| l == crate::console::label("r") || l == crate::console::label("python"))
}

/// Whether an agent runs this command, for those only you may run (`corral send`):
/// from a pane herdr sees an agent in, or from a shell outside herdr without a
/// terminal. The palette, the editor's keys and your own terminal pass. Like
/// by_the_user, it stops the plain way, not an agent set on passing for you.
pub(crate) fn agent_caller() -> bool {
    use std::io::IsTerminal;
    if std::env::var_os("HERDR_PLUGIN_ID").is_some() {
        return false;
    }
    match std::env::var("HERDR_PANE_ID") {
        // If herdr can't say what is in the pane (no answer, or no such pane), refuse:
        // better a key that has to be pressed again than an agent let through.
        Ok(pane) => match crate::herdr::panes(None) {
            Ok(list) => match list.iter().find(|p| crate::herdr::pane_id(p) == pane) {
                Some(p) => p.get("agent").str().is_some(),
                None => true,
            },
            Err(_) => true,
        },
        Err(_) => !std::io::stdin().is_terminal(),
    }
}

/// What a harness setting means, for the notice and for the approval popup.
pub(crate) fn meaning_of(key: &str, value: &str) -> Option<(String, String)> {
    let m = |t: &str, b: &str| Some((t.to_string(), b.to_string()));
    match (key, value) {
        ("agents", "on") => m(tr("Agents: on", "Agentes: activados"), tr("They run code in your console without asking. For public or synthetic data.", "Ejecutan código en tu consola sin preguntar. Para datos públicos o sintéticos.")),
        ("agents", "ask") => m(tr("Agents: ask", "Agentes: preguntan"), tr("Each request waits until you approve it.", "Cada petición espera hasta que la apruebes.")),
        ("agents", "balanced") => m(tr("Agents: balanced", "Agentes: equilibrado"), tr("Only high-risk requests wait for your approval: deleting files or changing ones from before the session, system commands, the network, packages, credentials, sending data out, code Corral can't read, ending or clearing the session, SQL that changes or deletes existing data, writes a file, attaches a database or installs or loads an extension. Corral finds them by the names of the calls in the code and, for an overwrite, by the path written in it: a call it doesn't know, or an overwrite whose path is in a variable, runs without asking.", "Solo las peticiones de alto riesgo esperan tu aprobación: borrar archivos o cambiar los que había antes de la sesión, comandos del sistema, la red, paquetes, credenciales, sacar datos, código que Corral no puede leer, terminar o vaciar la sesión, SQL que cambia o borra datos existentes, escribe un archivo, adjunta una base de datos o instala o carga una extensión. Corral las encuentra por el nombre de las llamadas en el código y, en una sobrescritura, por la ruta escrita en ella: una llamada que no conoce, o una sobrescritura cuya ruta está en una variable, se ejecuta sin preguntar.")),
        ("agents", "off") => m(tr("Agents: off", "Agentes: desactivados"), tr("They can't run code in your consoles.", "No pueden ejecutar código en tus consolas.")),
        ("agent_output", "full") => m(tr("Agent output: full", "Salida para agentes: completa"), tr("They see what their code prints, and new plots.", "Ven lo que imprime su código, y los gráficos nuevos.")),
        ("agent_output", "review") => m(tr("Agent output: review", "Salida para agentes: revisar"), tr("You see each result first, and decide whether they get it.", "Ves cada resultado primero y decides si lo reciben.")),
        ("agent_output", "structure") => m(tr("Agent output: structure", "Salida para agentes: estructura"), tr("They see whether it worked and the shape of objects, without values. Keep agents on ask: they write the code.", "Ven si funcionó y la forma de los objetos, sin valores. Deja los agentes en ask: ellos escriben el código.")),
        ("audit_days", "forever") => m(tr("Audit log: kept for good", "Registro de auditoría: se guarda siempre"), tr("Corral never deletes what agents ran.", "Corral nunca borra lo que ejecutaron los agentes.")),
        ("audit_days", d) => Some((trf!("Audit log: {d} days", "Registro de auditoría: {d} días"), trf!("Entries older than {d} days are deleted.", "Se borran las entradas de más de {d} días."))),
        ("audit_forward", "off") => m(tr("Audit log: no copy", "Registro de auditoría: sin copia"), tr("Only the log on this machine keeps what agents ran, and anything running as you can change it.", "Solo el registro de esta máquina guarda lo que ejecutaron los agentes, y cualquier programa que corra como tú puede cambiarlo.")),
        ("audit_forward", "system") => m(tr("Audit log: a copy in the system log", "Registro de auditoría: una copia en el registro del sistema"), tr("Each new line also goes to the system log (logger), whose files programs running as you can't change. corral doctor says whether the last one got there.", "Cada línea nueva va también al registro del sistema (logger), cuyos archivos no pueden cambiar los programas que corren como tú. corral doctor dice si la última llegó.")),
        ("audit_forward", v) if crate::otlp::target(v).is_some() => {
            let url = crate::otlp::target(v).unwrap_or_default();
            Some((tr("Audit log: a copy in OpenTelemetry", "Registro de auditoría: una copia en OpenTelemetry").to_string(),
                  trf!("Each new line also goes, as an OpenTelemetry log record, to the collector at {url}, with curl. corral doctor says whether the last one got there.",
                       "Cada línea nueva va también, como registro de OpenTelemetry, al colector en {url}, con curl. corral doctor dice si la última llegó.")))
        }
        ("audit_forward", cmd) => Some((tr("Audit log: a copy elsewhere", "Registro de auditoría: una copia en otro lugar").to_string(), trf!("Each new line also goes, on its input, to this command, which runs as you: {cmd}. corral doctor says whether the last one got there.", "Cada línea nueva va también, por su entrada, a este comando, que corre como tú: {cmd}. corral doctor dice si la última llegó."))),
        ("audit_forward_content", "line") => m(tr("Audit log copies: whole lines", "Copias del registro de auditoría: líneas completas"), tr("The copy gets each line as the log has it, the agents' code included.", "La copia recibe cada línea tal como la tiene el registro, con el código de los agentes.")),
        ("audit_forward_content", "digest") => m(tr("Audit log copies: fingerprints", "Copias del registro de auditoría: huellas"), tr("The copy gets only each line's time and SHA-256, none of its code; corral audit --digests lists the same for the log on this machine, to compare.", "La copia recibe solo la hora y el SHA-256 de cada línea, nada de su código; corral audit --digests lista lo mismo para el registro de esta máquina, para comparar.")),
        ("approval_notice", "on") => m(tr("Approvals: with a notice", "Aprobaciones: con aviso"), tr("When a request waits 3 seconds for your answer, your desktop shows a notice, and herdr too if its notices are on, without the code.", "Cuando una petición espera tu respuesta 3 segundos, tu escritorio muestra un aviso, y herdr también si tiene sus avisos activados, sin el código.")),
        ("agent_hint", "on") => m(tr("Agents: told at their start", "Agentes: avisados al arrancar"), tr("An agent started in a workspace with Corral's panes hears that the user's session is there, to run its code with corral eval.", "Un agente que arranca en un workspace con los paneles de Corral sabe que la sesión del usuario está ahí, para ejecutar su código con corral eval.")),
        ("agent_hint", "off") => m(tr("Agents: not told at their start", "Agentes: sin aviso al arrancar"), tr("Only their skill tells agents about Corral; they may run R or Python on their own, outside your console and the audit log.", "Solo su skill les habla de Corral; pueden ejecutar R o Python por su cuenta, fuera de tu consola y del registro de auditoría.")),
        ("approval_notice", "off") => m(tr("Approvals: no notice", "Aprobaciones: sin aviso"), tr("A request that waits for your answer shows only its popup in herdr.", "Una petición que espera tu respuesta muestra solo su ventana en herdr.")),
        ("approval_review", "on") => m(tr("Approvals: reviewed first", "Aprobaciones: con revisión antes"), tr("When an agent asks you to approve a script, a second agent with clean context reviews its decisions first, and its verdict comes in the popup. It sends the script, and what its verification measured, to the reviewer's model (your Claude Code's, unless review_agent chooses agy or a command of yours), and spends your account's tokens (with Claude Code, about USD 0.08 a review). Never for a sensitive project.", "Cuando un agente te pide aprobar un script, un segundo agente con contexto limpio revisa antes sus decisiones, y su veredicto llega en la ventana. Envía el script, y lo que midió su verificación, al modelo del revisor (el de tu Claude Code, salvo que review_agent elija agy o un comando tuyo), y gasta tokens de tu cuenta (con Claude Code, cerca de USD 0,08 por revisión). Nunca en un proyecto sensible.")),
        ("review_agent", "claude") => m(tr("Reviewer: Claude Code", "Revisor: Claude Code"), tr("A review sends the script, and what its verification measured, to Anthropic's model through your Claude Code, and spends your account's tokens (about USD 0.08 a review). review_model chooses the model; by default, your Claude Code's.", "Una revisión envía el script, y lo que midió su verificación, al modelo de Anthropic a través de tu Claude Code, y gasta tokens de tu cuenta (cerca de USD 0,08 por revisión). review_model elige el modelo; por defecto, el de tu Claude Code.")),
        ("review_agent", "agy") => m(tr("Reviewer: Antigravity (agy)", "Revisor: Antigravity (agy)"), tr("A review sends the script, and what its verification measured, to Google's model through your agy and its Google account: Gemini 4 Neon at high effort, unless review_model names another (agy models lists them). It takes longer than Claude Code, a few minutes, and Corral asks agy to delete its conversation from its history once it answered (the report says when agy doesn't).", "Una revisión envía el script, y lo que midió su verificación, al modelo de Google a través de tu agy y su cuenta de Google: Gemini 4 Neon con esfuerzo alto, salvo que review_model nombre otro (agy models los lista). Tarda más que Claude Code, unos minutos, y Corral le pide a agy borrar su conversación del historial cuando responde (el informe dice cuando agy no lo hace).")),
        ("review_agent", "auto") => m(tr("Reviewer: Claude Code, else agy", "Revisor: Claude Code, si no agy"), tr("A review goes to Claude Code when it is installed, else to Antigravity (agy).", "Una revisión va a Claude Code si está instalado; si no, a Antigravity (agy).")),
        ("review_agent", c) => Some((tr("Reviewer: your command", "Revisor: tu comando").into(), trf!(
            "Corral runs {c} with the brief on its input, the reviewer's role in CORRAL_REVIEW_SYSTEM, the JSON its answer takes in CORRAL_REVIEW_SCHEMA and review_model in CORRAL_REVIEW_MODEL, and reads that JSON from its output. Where the script goes is up to it.",
            "Corral corre {c} con el resumen en su entrada, el rol del revisor en CORRAL_REVIEW_SYSTEM, el JSON que toma su respuesta en CORRAL_REVIEW_SCHEMA y review_model en CORRAL_REVIEW_MODEL, y lee ese JSON de su salida. Adónde va el script depende de él."))),
        ("review_model", "default") => m(tr("Reviewer's model: its own", "Modelo del revisor: el suyo"), tr("Claude Code's own model, or Gemini 4 Neon at high effort with agy.", "El modelo propio de Claude Code, o Gemini 4 Neon con esfuerzo alto con agy.")),
        ("review_model", model) => Some((trf!("Reviewer's model: {model}", "Modelo del revisor: {model}"), tr(
            "The reviewer review_agent names runs with this model; it must be one that reviewer knows (agy models lists agy's; Claude Code takes its --model names). Choosing another reviewer puts its own model back.",
            "El revisor que nombra review_agent corre con este modelo; debe ser uno que ese revisor conozca (agy models lista los de agy; Claude Code acepta los nombres de su --model). Elegir otro revisor vuelve a su modelo propio.").into())),
        ("approval_review", "off") => m(tr("Approvals: no review first", "Aprobaciones: sin revisión antes"), tr("An agent's request to approve a script reaches you with what its verification found, without a second agent's review; corral review and the palette still review one when you ask.", "La petición de un agente para aprobar un script te llega con lo que encontró su verificación, sin la revisión de un segundo agente; corral review y la paleta siguen revisando uno cuando lo pides.")),
        ("turn_review", "on") => m(tr("Agents' turns: reviewed at their end", "Turnos de los agentes: revisados al terminar"), tr("When the code an agent ran for your request does more than look at the data (it filters, joins, recodes, computes a result, fits a model, writes a file…), a second agent with clean context reviews it from Corral's record before the agent answers you, and what it finds goes back to the agent. It sends that code, what Corral recorded of it, your request and your latest messages before it to the reviewer's model (review_agent), and spends your account's tokens (with Claude Code, about USD 0.03 a turn reviewed). Turns that only look at data (head, names, a summary, reading a file) aren't reviewed. Never for a sensitive project.", "Cuando el código que un agente corrió para tu pedido hace más que mirar los datos (filtra, cruza, recodifica, calcula un resultado, ajusta un modelo, escribe un archivo…), un segundo agente con contexto limpio lo revisa desde el registro de Corral antes de que el agente te responda, y lo que encuentra vuelve al agente. Envía ese código, lo que Corral registró de él, tu pedido y tus últimos mensajes anteriores al modelo del revisor (review_agent), y gasta tokens de tu cuenta (con Claude Code, cerca de USD 0,03 por turno revisado). Los turnos que solo miran datos (head, names, un resumen, leer un archivo) no se revisan. Nunca en un proyecto sensible.")),
        ("turn_review", "off") => m(tr("Agents' turns: not reviewed", "Turnos de los agentes: sin revisión"), tr("What an agent does for your request reaches you without a second agent's review; scripts are still reviewed when you ask, and before an agent's request to approve one.", "Lo que un agente hace para tu pedido te llega sin la revisión de un segundo agente; los scripts se siguen revisando cuando lo pides, y antes de que un agente pida aprobar uno.")),
        ("telemetry", "on") => m(tr("Anonymous count: on", "Conteo anónimo: activado"), tr("The installer counts each install, update or stop with one anonymous ping (version, system and country), and once a week opening the workspace counts that Corral is in use (version, system, country, how long it has been installed and on how many days it was opened).", "El instalador cuenta cada instalación, actualización o detención con un ping anónimo (versión, sistema y país), y una vez por semana, al abrir el espacio de trabajo, Corral cuenta que se está usando (versión, sistema, país, hace cuánto está instalado y cuántos días se abrió).")),
        ("telemetry", "off") => m(tr("Anonymous count: off", "Conteo anónimo: desactivado"), tr("Corral sends nothing when it installs, updates or stops, nor when you open the workspace, in any shell.", "Corral no envía nada al instalar, actualizar o detenerse, ni al abrir el espacio de trabajo, en ninguna shell.")),
        _ => None,
    }
}

/// Apply `changes` (key, value) once the user has approved every loosening among them, as
/// the settings are when they are saved. Answering can take minutes: after each answer the
/// settings are read again, and a loosening the user hasn't approved (a rule changed
/// meanwhile, from the palette say) asks again. What else changed meanwhile stays.
pub(crate) fn apply_confirmed(changes: &[(&str, &str)]) -> Result<(), String> {
    apply_confirmed_then(changes, |_, _| {})
}

/// apply_confirmed, with `then` adjusting the settings in the same save, told what they
/// were when that save read them.
pub(crate) fn apply_confirmed_then(changes: &[(&str, &str)], then: impl Fn(&Value, &mut Value)) -> Result<(), String> {
    let mut approved: Vec<(String, String, String)> = Vec::new();
    loop {
        let mut cfg = env::config();
        let pending: Vec<(&str, &str, String, String)> = changes.iter()
            .filter_map(|&(k, v)| loosens(&cfg, k, v).map(|(from, to)| (k, v, from, to)))
            .filter(|(k, _, from, to)| !approved.iter().any(|(ak, af, at)| ak == k && af == from && at == to))
            .collect();
        if pending.is_empty() || by_the_user() {
            let read = cfg.clone();
            for &(k, v) in changes {
                cfg.set(k, v.into());
            }
            then(&read, &mut cfg);
            return try_write_config(&cfg).map_err(|e| trf!("couldn't save the settings: {e}", "no pude guardar los ajustes: {e}"));
        }
        for (k, v, from, to) in pending {
            confirm_if_loosened(&cfg, k, v)?;
            approved.push((k.to_string(), from, to));
        }
    }
}

/// Loosening the harness from an agent's pane, or a shell without a terminal, waits
/// for the user's approval in a popup; from the palette or the user's own terminal
/// it doesn't. Tightening never asks.
pub(crate) fn confirm_if_loosened(cfg: &Value, key: &str, value: &str) -> Result<(), String> {
    match loosens(cfg, key, value) {
        Some((from, to)) if !by_the_user() => {
            let meaning = meaning_of(key, value).map(|(_, body)| body).unwrap_or_default();
            crate::eval::confirm_setting(key, &from, &to, &meaning)
        }
        _ => Ok(()),
    }
}

/// The model `review_agent agent [model]` puts in effect when its ask wouldn't be heard
/// otherwise (from, to): it isn't the new reviewer's own, the same reviewer didn't run it
/// already, and its name isn't new, which asks on its own (loosens). A model the settings
/// kept, for another reviewer or one auto ignored, then reaches this reviewer unasked.
fn model_unasked(cfg: &Value, agent: &str, model: Option<&str>, installed: impl Fn(&str) -> bool) -> Option<(String, String)> {
    use crate::review::Reviewer;
    if model.is_some_and(|m| loosens(cfg, "review_model", m).is_some()) {
        return None;
    }
    let before = Reviewer::from_config(cfg, &installed);
    let mut after = cfg.clone();
    after.set("review_agent", agent.into());
    match model {
        Some(m) => after.set("review_model", m.into()),
        // As the save does: another reviewer drops the model.
        None if Reviewer::from_config(&after, &installed).tool != before.tool => after.remove("review_model"),
        None => {}
    }
    let now = Reviewer::from_config(&after, &installed);
    let mut own = after.clone();
    own.remove("review_model");
    if now.model == Reviewer::from_config(&own, &installed).model || (now.tool == before.tool && now.model == before.model) {
        return None;
    }
    let from = if now.tool == before.tool { before.model.unwrap_or_else(|| "default".into()) } else { "default".into() };
    Some((from, now.model.unwrap_or_default()))
}

/// `corral config [KEY [VALUE]]`: read or change Corral's settings.
pub fn cmd_config(args: &[String]) -> Result<(), String> {
    if env::wants_help(args) {
        println!("{}", config_usage());
        return Ok(());
    }
    let mut cfg = env::config();
    if args.len() == 1 && args[0] == "language" {
        println!("{}", crate::i18n::resolve());
        return Ok(());
    }
    let (Some(key), Some(value)) = (args.first(), args.get(1)) else {
        let shown = match args.first() {
            Some(k) => cfg.get(k).clone(),
            None => cfg,
        };
        println!("{}", shown.to_json());
        return Ok(());
    };
    // From the palette (a plugin action) there is no terminal to print to.
    let say = |title: &str, body: &str| {
        if std::env::var_os("HERDR_PLUGIN_ID").is_some() {
            env::notify(title, body);
        } else {
            println!("{title}: {body}");
        }
    };
    if key == "language" {
        let lang = crate::i18n::normalize(value).ok_or_else(|| trf!("language takes: {}", "language acepta: {}", crate::i18n::LANGUAGES.join(", ")))?;
        cfg.set("language", lang.into());
        write_config(&cfg);
        if lang == "es" {
            say("Corral en español", "Todo cambia ahora; el editor de scripts, al volver a abrirlo. Los comandos siguen en inglés.");
        } else {
            say("Corral in English", "Everything switches now; the script editor when you open it again.");
        }
        return Ok(());
    }
    if key == "theme" {
        // A theme for Corral and herdr together; choosing another theme in herdr drops it.
        let names = own_names();
        if value != "herdr" && !names.contains(&value.as_str()) {
            let mut all: Vec<&str> = names.clone();
            all.push("herdr");
            all.sort();
            return Err(trf!("theme takes: {}", "theme acepta: {}", all.join(", ")));
        }
        if value == "herdr" {
            choose(None)?;
            say(tr("herdr theme", "Tema de herdr"), &trf!("Corral follows {}", "Corral sigue {}", herdr_theme().0));
        } else if choose(own(value))? {
            say(&trf!("{value} theme", "Tema {value}"), tr("in Corral and herdr; choose another theme in herdr (ctrl+b s) and Corral follows it",
                                                          "en Corral y en herdr; al elegir otro tema en herdr (ctrl+b s), Corral lo sigue"));
        } else {
            say(&trf!("{value} theme", "Tema {value}"), tr("in Corral; herdr keeps your [theme.custom] colors", "en Corral; herdr mantiene tus colores de [theme.custom]"));
        }
        return Ok(());
    }
    if key == "audit_days" {
        if value != "forever" && !value.parse::<i64>().is_ok_and(|d| d >= 1) {
            return Err(tr("audit_days takes a number of days (1 or more) or forever",
                          "audit_days acepta un número de días (1 o más) o forever").into());
        }
        apply_confirmed(&[(key.as_str(), value.as_str())])?;
        crate::audit::prune(); // what is older goes now, once the setting is saved
        if let Some((title, body)) = meaning_of(key, value) {
            say(&title, &body);
        }
        return Ok(());
    }
    if key == "audit_forward" {
        // `otlp URL` or a command typed without quotes arrives as several words: all of them
        // are the value, not just the first.
        let joined = args[1..].join(" ");
        let value = &joined;
        if value.trim().is_empty() {
            return Err(tr("audit_forward takes a command that gets each new line on its input, system for the system log, otlp [URL] for an OpenTelemetry collector, or off",
                          "audit_forward acepta un comando que recibe cada línea nueva por su entrada, system para el registro del sistema, otlp [URL] para un colector de OpenTelemetry, u off").into());
        }
        crate::otlp::check(value)?;
        apply_confirmed(&[(key.as_str(), value.trim())])?;
        if let Some((title, body)) = meaning_of(key, value.trim()) {
            say(&title, &body);
        }
        return Ok(());
    }
    if key == "agent" {
        cfg.set(key, value.as_str().into());
        write_config(&cfg);
        let cmd = value.split_whitespace().next().unwrap_or("");
        let name = env::agent_name(value);
        if value == "none" {
            say(tr("Agent pane: a shell", "Panel del agente: una shell"),
                tr("The next layout you open has no agent, and a shell in its place.", "El próximo layout que abras no tiene agente: tiene una shell en su lugar."));
        } else if env::which(cmd).is_none() {
            say(&trf!("Agent pane: {name}", "Panel del agente: {name}"),
                &trf!("{cmd} isn't on the PATH Corral sees, so the next layout may not find it. Install it, or choose another agent.",
                      "{cmd} no está en el PATH que ve Corral, así que el próximo layout podría no encontrarlo. Instálalo, o elige otro agente."));
        } else {
            say(&trf!("Agent pane: {name}", "Panel del agente: {name}"),
                tr("The next layout you open (ctrl+b a) runs it.", "El próximo layout que abras (ctrl+b a) lo abre."));
        }
        return Ok(());
    }
    // The reviewer and its model: an agent's change waits for your yes (loosens_with). A
    // model belongs to one reviewer, so choosing another reviewer puts its own model back.
    if key == "review_agent" || key == "review_model" {
        let value = value.trim();
        if value.is_empty() {
            return Err(trf!("{key} takes {}", "{key} acepta {}", if key == "review_agent" { "claude, agy, auto or a command" } else { "a model's name, or default" }));
        }
        // A model goes with the reviewer you named: with auto, either can review.
        let named = |cfg: &Value| matches!(cfg.get("review_agent").str().map(str::trim), Some(c) if !c.is_empty() && c != "auto");
        if key == "review_model" && value != "default" && !named(&env::config()) {
            return Err(tr("review_model goes with the reviewer you name: corral config review_agent claude (or agy) first",
                          "review_model va con el revisor que nombras: primero corral config review_agent claude (o agy)").into());
        }
        // A reviewer and its model in one save, as the settings window chooses them:
        // corral config review_agent claude opus (default: the reviewer's own).
        let model = args.get(2).map(|m| m.trim()).filter(|m| !m.is_empty());
        if model.is_some() && !(key == "review_agent" && matches!(value, "claude" | "agy")) {
            return Err(tr("only review_agent claude or agy takes a model after it (a command with spaces goes in quotes)",
                          "solo review_agent claude o agy lleva un modelo después (un comando con espacios va entre comillas)").into());
        }
        let mut changes = vec![(key.as_str(), value)];
        changes.extend(model.map(|m| ("review_model", m)));
        let installed = |p: &str| env::which(p).is_some();
        // A model kept for the reviewer before, or one auto ignored, isn't one you approved
        // for this reviewer: an agent's change asks for it too.
        if key == "review_agent" && !by_the_user() {
            if let Some((from, to)) = model_unasked(&env::config(), value, model, installed) {
                let meaning = meaning_of("review_model", &to).map(|(_, b)| b).unwrap_or_default();
                crate::eval::confirm_setting("review_model", &from, &to, &meaning)?;
            }
        }
        // Another reviewer drops the model, in the same save and judged on the settings that
        // save read, so agy never gets Claude's model and a model set meanwhile for the same
        // reviewer stays.
        apply_confirmed_then(&changes, |read, cfg| {
            let tool = |c: &Value| crate::review::Reviewer::from_config(c, installed).tool;
            if key == "review_agent" && model.is_none() && tool(read) != tool(cfg) {
                cfg.remove("review_model");
            }
        })?;
        let now = crate::review::Reviewer::chosen();
        let (title, body) = match model {
            Some(_) => (trf!("Reviewer: {}", "Revisor: {}", now.shown()),
                        meaning_of(key, value).map(|(_, b)| b).unwrap_or_default()),
            None => meaning_of(key, value).unwrap_or_default(),
        };
        let body = if now.found() == Some(false) { format!("{body} {}", now.missing()) } else { body };
        say(&title, &body);
        return Ok(());
    }
    if key == "plot_size" {
        let Some(size) = crate::mirador::plot_size(value) else {
            return Err(tr("plot_size takes window, or a size in pixels as WIDTHxHEIGHT (like 1000x650)",
                          "plot_size acepta window, o un tamaño en píxeles como ANCHOxALTO (como 1000x650)").into());
        };
        cfg.set(key, crate::mirador::plot_size_text(size).into());
        write_config(&cfg);
        match size {
            None => say(tr("Plots: the window's size", "Gráficos: del tamaño de la ventana"),
                        tr("Mirador draws R plots to fit its window.", "Mirador dibuja los gráficos de R a la medida de su ventana.")),
            Some((w, h)) => say(&trf!("Plots: {w} × {h}", "Gráficos: {w} × {h}"),
                                tr("Mirador draws R plots at this size, whatever its window; a smaller window shows them scaled down.",
                                   "Mirador dibuja los gráficos de R de este tamaño, sea cual sea su ventana; una ventana más chica los muestra reducidos.")),
        }
        return Ok(());
    }
    // Projects' profiles are a map, set one folder at a time with `corral profile`,
    // which asks before loosening: a value here would replace all of them unasked.
    if key == "projects" {
        return Err(tr("a project's profile is set with corral profile open|balanced|standard|sensitive --project (or --project --clear)",
                      "el perfil de un proyecto se fija con corral profile open|balanced|standard|sensitive --project (o --project --clear)").into());
    }
    if key == "checkpoint_max_mb" && !value.parse::<u64>().is_ok_and(|mb| mb >= 1) {
        return Err(tr("checkpoint_max_mb takes a size in MB (1 or more)", "checkpoint_max_mb acepta un tamaño en MB (1 o más)").into());
    }
    let allowed: &[(&str, &[&str])] = &[("agents", &["off", "ask", "balanced", "on"]), ("checkpoints", &["on", "off"]), ("agent_output", &["full", "review", "structure"]),
                                         ("images", &["auto", "kitty", "symbols"]), ("mirador_window", &["right", "free"]),
                                         ("ark_frontend", &["corral", "jupyter"]), ("python_lsp", &["ty", "pylsp"]),
                                         ("start", &["r", "python"]), ("telemetry", &["on", "off"]), ("update_check", &["on", "quiet", "off"]),
                                         ("terminal_tab", &["on", "off"]), ("approval_notice", &["on", "off"]), ("approval_review", &["on", "off"]), ("turn_review", &["on", "off"]), ("agent_hint", &["on", "off"]),
                                         ("editor_buttons", &["on", "off"]), ("audit_forward_content", &["line", "digest"])];
    if let Some((_, values)) = allowed.iter().find(|(k, _)| k == key) {
        if !values.contains(&value.as_str()) {
            let mut v = values.to_vec();
            v.sort();
            return Err(trf!("{key} takes: {}", "{key} acepta: {}", v.join(", ")));
        }
    }
    apply_confirmed(&[(key.as_str(), value.as_str())])?;
    // Off means no copy on disk: those of consoles that have ended go now, and each
    // running console deletes its own at its next command. What can't be deleted is said.
    let left = if key == "checkpoints" && value == "off" {
        env::remove_ended_checkpoints(&env::state_dir().join("checkpoints")).1
    } else {
        Vec::new()
    };
    // The security settings come from the settings window too: say what they mean.
    let meaning = meaning_of(key, value).or_else(|| match (key.as_str(), value.as_str()) {
        ("checkpoints", "on") => Some((tr("Checkpoints: on", "Respaldos: activados").to_string(), tr("If R or Python crashes, the next console in the project gets the objects back.", "Si R o Python se cae, la próxima consola del proyecto recupera los objetos.").to_string())),
        ("checkpoints", "off") => Some((tr("Checkpoints: off", "Respaldos: desactivados").to_string(), tr("A crash loses the session's objects. Copies of consoles that have ended are deleted now; each running console deletes its own at its next command.", "Una caída pierde los objetos de la sesión. Los respaldos de consolas que terminaron se borran ahora; cada consola abierta borra el suyo en su próximo comando.").to_string())),
        ("start", "r") => Some((tr("Corral starts with R", "Corral parte con R").to_string(), tr("New layouts open the R console and an R draft.", "Los layouts nuevos abren la consola de R y un borrador de R.").to_string())),
        ("start", "python") => Some((tr("Corral starts with Python", "Corral parte con Python").to_string(), tr("New layouts open the Python console and a Python draft.", "Los layouts nuevos abren la consola de Python y un borrador de Python.").to_string())),
        ("terminal_tab", "on") => Some((tr("Terminal tab: on", "Pestaña terminal: activada").to_string(), tr("A new layout opens a tab named terminal next to it, with a shell in the project folder.", "Un layout nuevo abre junto a él una pestaña llamada terminal, con una shell en la carpeta del proyecto.").to_string())),
        ("terminal_tab", "off") => Some((tr("Terminal tab: off", "Pestaña terminal: desactivada").to_string(), tr("New layouts open without the terminal tab; corral layout --shell adds a shell next to the variables.", "Los layouts nuevos abren sin la pestaña terminal; corral layout --shell agrega una shell junto a las variables.").to_string())),
        ("editor_buttons", "on") => Some((tr("Editor buttons: on", "Botones del editor: activados").to_string(), tr("The script editor has buttons to run the code: ▷ and ▷▷ in its status bar, and Run Cell and Run Above on each chunk of a document.", "El editor de scripts tiene botones para ejecutar el código: ▷ y ▷▷ en su barra de estado, y Ejecutar chunk y Ejecutar arriba en cada chunk de un documento.").to_string())),
        ("editor_buttons", "off") => Some((tr("Editor buttons: off", "Botones del editor: desactivados").to_string(), tr("The script editor has no buttons; the keys still run the code (Ctrl+R, F5, F6, F7).", "El editor de scripts queda sin botones; las teclas siguen ejecutando el código (Ctrl+R, F5, F6, F7).").to_string())),
        ("update_check", "on") => Some((tr("New versions: Corral offers them", "Versiones nuevas: Corral te las ofrece").to_string(), tr("Once a day at most, opening the workspace asks GitHub for the latest version, says so when there is a newer one, and offers to install it in a popup, once a week at most.", "Como mucho una vez al día, al abrir el espacio de trabajo Corral le pregunta a GitHub cuál es la última versión, avisa si hay una más nueva y te ofrece instalarla en una ventana, como mucho una vez por semana.").to_string())),
        ("update_check", "quiet") => Some((tr("New versions: Corral tells you", "Versiones nuevas: Corral te avisa").to_string(), tr("Once a day at most, opening the workspace asks GitHub for the latest version, and when there is a newer one says so at the foot of the variables pane and once on your desktop, without the popup that offers it.", "Como mucho una vez al día, al abrir el espacio de trabajo Corral le pregunta a GitHub cuál es la última versión, y si hay una más nueva avisa al pie del panel de variables y una vez en tu escritorio, sin la ventana que te la ofrece.").to_string())),
        ("update_check", "off") => Some((tr("New versions: no check", "Versiones nuevas: sin revisar").to_string(), tr("Corral doesn't ask GitHub for new versions; corral update still checks when you run it.", "Corral no le pregunta a GitHub por versiones nuevas; corral update sigue revisando cuando lo corres.").to_string())),
        _ => None,
    });
    match meaning {
        Some((title, body)) => say(&title, &body),
        None => println!("{key} = {value}"),
    }
    if !left.is_empty() {
        let said = trf!("Some checkpoints couldn't be deleted; remove them by hand:\n  {}",
                        "Algunos respaldos no se pudieron borrar; bórralos a mano:\n  {}", left.join("\n  "));
        // From the palette nobody reads stderr: the popup lists them.
        if crate::problem::unseen() {
            crate::problem::show(tr("Checkpoints", "Respaldos"), &said);
        } else {
            eprintln!("[corral] {said}");
        }
    }
    Ok(())
}

#[cfg(test)]
mod harness_tests {
    use super::*;

    /// loosens on a fresh installation (no install record from before balanced), whatever
    /// this machine has installed.
    fn loosens(cfg: &Value, key: &str, value: &str) -> Option<(String, String)> {
        loosens_with(cfg, key, value, false)
    }

    fn cfg(json: &str) -> Value {
        crate::json::parse(json).unwrap()
    }

    #[test]
    fn more_room_for_agents_is_loosening() {
        let c = cfg(r#"{"agents":"ask","agent_output":"structure","audit_days":"90"}"#);
        assert_eq!(loosens(&c, "agents", "on"), Some(("ask".into(), "on".into())));
        assert_eq!(loosens(&c, "agents", "off"), None, "tightening never asks");
        assert_eq!(loosens(&c, "agents", "ask"), None, "no change");
        assert_eq!(loosens(&c, "agent_output", "full"), Some(("structure".into(), "full".into())));
        assert_eq!(loosens(&c, "agent_output", "review"), Some(("structure".into(), "review".into())));
        assert_eq!(loosens(&c, "audit_days", "30"), Some(("90".into(), "30".into())), "a shorter record");
        assert_eq!(loosens(&c, "audit_days", "365"), None);
        assert_eq!(loosens(&c, "audit_days", "forever"), None);
        assert_eq!(loosens(&c, "theme", "herdr"), None, "not a harness setting");
    }

    /// The copy of the audit log runs a command on every line, and decides what leaves the
    /// log: from an agent, any change asks, whichever way it goes.
    #[test]
    fn any_change_to_the_audit_logs_copy_asks() {
        let none = cfg("{}");
        assert_eq!(loosens(&none, "audit_forward", "system"), Some(("off".into(), "system".into())));
        assert_eq!(loosens(&none, "audit_forward", "off"), None, "no change");
        let system = cfg(r#"{"audit_forward":"system","audit_forward_content":"digest"}"#);
        assert_eq!(loosens(&system, "audit_forward", "off"), Some(("system".into(), "off".into())));
        assert_eq!(loosens(&system, "audit_forward", "curl -d @- https://example.org"),
                   Some(("system".into(), "curl -d @- https://example.org".into())));
        assert_eq!(loosens(&system, "audit_forward", "system"), None);
        assert_eq!(loosens(&system, "audit_forward", "otlp"), Some(("system".into(), "otlp".into())), "a collector is somewhere else");
        assert_eq!(loosens(&cfg(r#"{"audit_forward":"otlp"}"#), "audit_forward", "otlp https://collector.example.org"),
                   Some(("otlp".into(), "otlp https://collector.example.org".into())), "and another collector, too");
        assert_eq!(loosens(&system, "audit_forward_content", "line"), Some(("digest".into(), "line".into())));
        assert_eq!(loosens(&none, "audit_forward_content", "digest"), Some(("line".into(), "digest".into())));
        assert_eq!(loosens(&none, "audit_forward_content", "line"), None);
        let p = |en: &str, es: &str| if crate::i18n::es() { es.to_string() } else { en.to_string() };
        assert!(meaning_of("audit_forward", "cat >> /srv/copy").is_some_and(|(_, body)| body.contains("cat >> /srv/copy")),
                "the popup shows the command an agent asks to set");
        assert!(meaning_of("audit_forward", "otlp https://collector.example.org").is_some_and(|(_, body)| body.contains("https://collector.example.org/v1/logs")),
                "and the collector's address, as the copies will use it");
        assert!(meaning_of("audit_forward_content", "digest").is_some_and(|(_, body)| body.contains(&p("none of its code", "nada de su código"))));
    }

    /// A reviewer an agent chose could say anything, and another one sends the script
    /// elsewhere: any change of reviewer or model waits for you when an agent asks for it.
    #[test]
    fn changing_the_reviewer_asks_both_ways() {
        assert_eq!(loosens(&cfg("{}"), "review_agent", "agy"), Some(("auto".into(), "agy".into())));
        assert_eq!(loosens(&cfg(r#"{"review_agent":"agy"}"#), "review_agent", "claude"), Some(("agy".into(), "claude".into())));
        assert_eq!(loosens(&cfg(r#"{"review_agent":"agy"}"#), "review_agent", "echo '{}'"), Some(("agy".into(), "echo '{}'".into())));
        assert_eq!(loosens(&cfg(r#"{"review_agent":"agy"}"#), "review_agent", "agy"), None);
        assert_eq!(loosens(&cfg("{}"), "review_agent", "auto"), None);
        assert_eq!(loosens(&cfg("{}"), "review_model", "gemini-4-neon-low"), Some(("default".into(), "gemini-4-neon-low".into())));
        assert_eq!(loosens(&cfg(r#"{"review_model":"x"}"#), "review_model", "default"), Some(("x".into(), "default".into())));
        assert!(meaning_of("review_agent", "agy").is_some_and(|(_, body)| body.contains("Google")));
        assert!(meaning_of("review_agent", "sh r.sh").is_some_and(|(_, body)| body.contains("CORRAL_REVIEW_SCHEMA")));
        assert!(meaning_of("review_model", "gemini-4-neon-low").is_some_and(|(title, _)| title.contains("gemini-4-neon-low")));
    }

    /// A model kept in the settings that would reach a reviewer you didn't approve it for asks
    /// too: one a command of yours ran, or one auto ignored; never the reviewer's own, the one
    /// it already runs, or a new name, which asks on its own.
    #[test]
    fn a_kept_model_asks_for_the_new_reviewer() {
        let both = |_: &str| true;
        let only_agy = |p: &str| p == "agy";
        let low = "gemini-4-neon-low";
        let mine = cfg(r#"{"review_agent":"sh mine.sh","review_model":"gemini-4-neon-low"}"#);
        assert_eq!(model_unasked(&mine, "agy", Some(low), both), Some(("default".into(), low.into())));
        // auto ran agy with its own model; naming agy brings back the low one kept.
        let auto = cfg(r#"{"review_model":"gemini-4-neon-low"}"#);
        assert_eq!(model_unasked(&auto, "agy", None, only_agy), Some((crate::review::AGY_MODEL.into(), low.into())));
        assert_eq!(model_unasked(&auto, "agy", Some(low), only_agy), Some((crate::review::AGY_MODEL.into(), low.into())));
        // The same reviewer and model, its own model, a new name, another reviewer with no model.
        let agy_low = cfg(r#"{"review_agent":"agy","review_model":"gemini-4-neon-low"}"#);
        assert_eq!(model_unasked(&agy_low, "agy", Some(low), both), None);
        assert_eq!(model_unasked(&agy_low, "agy", None, both), None);
        assert_eq!(model_unasked(&mine, "agy", Some("default"), both), None);
        assert_eq!(model_unasked(&mine, "agy", Some("gemini-4-neon-medium"), both), None);
        assert_eq!(model_unasked(&mine, "claude", None, both), None);
    }

    /// Without the notice, a request that waits goes unseen until you look: turning it off
    /// is a loosening, on by default; turning it back on never asks.
    #[test]
    fn turning_the_approval_notice_off_is_loosening() {
        assert_eq!(loosens(&cfg("{}"), "approval_notice", "off"), Some(("on".into(), "off".into())));
        assert_eq!(loosens(&cfg(r#"{"approval_notice":"on"}"#), "approval_notice", "off"), Some(("on".into(), "off".into())));
        assert_eq!(loosens(&cfg(r#"{"approval_notice":"off"}"#), "approval_notice", "on"), None);
        assert_eq!(loosens(&cfg(r#"{"approval_notice":"off"}"#), "approval_notice", "off"), None);
        assert!(meaning_of("approval_notice", "off").is_some_and(|(_, body)| body.contains(tr("popup", "ventana"))));
    }

    /// An agent can't turn off the review that comes before its own requests to approve.
    #[test]
    fn turning_the_approval_review_off_is_loosening() {
        assert_eq!(loosens(&cfg("{}"), "turn_review", "off"), Some(("on".into(), "off".into())));
        assert_eq!(loosens(&cfg(r#"{"turn_review":"off"}"#), "turn_review", "on"), None);
        assert!(meaning_of("turn_review", "on").is_some_and(|(_, body)| body.contains("USD")));
        assert_eq!(loosens(&cfg("{}"), "approval_review", "off"), Some(("on".into(), "off".into())));
        assert_eq!(loosens(&cfg(r#"{"approval_review":"off"}"#), "approval_review", "on"), None);
        assert!(meaning_of("approval_review", "on").is_some_and(|(_, body)| body.contains("USD")));
    }

    /// Turning the anonymous count on sends more than before (the weekly ping): an agent
    /// needs your yes for it, and the popup says what it sends. On by name is more than
    /// the default, since it starts the weekly count even where the installer never said
    /// it. Turning it off doesn't ask.
    #[test]
    fn turning_the_anonymous_count_on_is_loosening() {
        assert_eq!(loosens(&cfg(r#"{"telemetry":"off"}"#), "telemetry", "on"), Some(("off".into(), "on".into())));
        assert_eq!(loosens(&cfg("{}"), "telemetry", "on"), Some(("default".into(), "on".into())));
        assert_eq!(loosens(&cfg("{}"), "telemetry", "off"), None);
        assert_eq!(loosens(&cfg(r#"{"telemetry":"on"}"#), "telemetry", "off"), None);
        assert!(meaning_of("telemetry", "on").is_some_and(|(_, body)| body.contains(tr("once a week", "una vez por semana"))));
    }

    #[test]
    fn unreadable_settings_count_as_ask_for_loosening() {
        // config() marks settings it couldn't read; eval asks for everything then, so an
        // agent setting balanced (or on) is a loosening that needs the user's yes.
        let broken = crate::json::obj(vec![(crate::env::UNREADABLE, true.into())]);
        assert_eq!(loosens(&broken, "agents", "balanced"), Some(("ask".into(), "balanced".into())));
        assert_eq!(loosens(&broken, "agents", "ask"), None);
        assert_eq!(crate::eval::access_setting_with(&broken, false), "ask");
        // An installation from before balanced with no setting runs by ask: an agent
        // setting balanced loosens it, and needs the user's yes.
        let none = crate::json::Value::obj();
        assert_eq!(crate::eval::access_setting_with(&none, true), "ask");
        assert_eq!(loosens_with(&none, "agents", "balanced", true), Some(("ask".into(), "balanced".into())));
        // A valid empty file is a new installation: balanced, and setting balanced changes nothing.
        assert_eq!(loosens(&crate::json::Value::obj(), "agents", "balanced"), None);
    }

    #[test]
    fn missing_settings_count_as_their_defaults() {
        let c = cfg("{}");
        // balanced is the default: on loosens it; ask tightens it; balanced changes nothing.
        assert_eq!(loosens(&c, "agents", "on"), Some(("balanced".into(), "on".into())));
        assert_eq!(loosens(&c, "agents", "ask"), None, "tightening");
        assert_eq!(loosens(&c, "agents", "balanced"), None, "no change");
        assert_eq!(loosens(&cfg(r#"{"agents":"ask"}"#), "agents", "balanced"), Some(("ask".into(), "balanced".into())));
        assert_eq!(loosens(&c, "agent_output", "full"), None, "full is already the default");
        assert_eq!(loosens(&c, "audit_days", "7"), Some(("90".into(), "7".into())));
        let forever = cfg(r#"{"audit_days":"forever"}"#);
        assert_eq!(loosens(&forever, "audit_days", "365"), Some(("forever".into(), "365".into())));
    }

    /// A setting changed from a pane herdr sees an agent in, or from a Corral console
    /// (where an agent's request runs), isn't the user at a terminal; a plain pane is.
    #[test]
    fn a_console_pane_is_not_the_users_terminal() {
        let pane = |json: &str| json::parse(json).unwrap();
        assert!(not_the_users_terminal(&pane(r#"{"pane_id":"w1:p2","agent":"claude"}"#)));
        assert!(not_the_users_terminal(&pane(r#"{"pane_id":"w1:p3","label":"corral:python"}"#)));
        assert!(not_the_users_terminal(&pane(r#"{"pane_id":"w1:p4","label":"corral:r"}"#)));
        assert!(!not_the_users_terminal(&pane(r#"{"pane_id":"w1:p5","label":"corral:vars"}"#)));
        assert!(!not_the_users_terminal(&pane(r#"{"pane_id":"w1:p6"}"#)));
    }

    fn base(name: &str) -> Value {
        let colours = PALETTES.iter().find(|(n, _)| *n == name).unwrap().1;
        obj(KEYS.iter().zip(colours).map(|(k, v)| (*k, v.into())).collect())
    }

    /// Each own theme gives both sides, herdr's colours and Corral's: reading herdr's side
    /// must give Corral's, with nothing left from the base palette under it.
    #[test]
    fn herdrs_own_colours_reach_every_key_of_the_palette() {
        for theme in OWN_THEMES {
            let custom = obj(theme.herdr.iter().map(|(k, v)| (*k, (*v).into())).collect());
            let mut p = base("tokyo-night");
            dress(&mut p, &custom);
            for (k, v) in KEYS.iter().zip(theme.colours) {
                // The one shade a theme sets apart: dark-2026's overlay0 is a little darker in herdr.
                let want = if *k == "dim" && theme.name == "dark-2026" { "#555555" } else { v };
                assert_eq!(p.get(k).str(), Some(want), "{} {k}", theme.name);
            }
            // Corral takes back only the colours it put there, so it must know them as its own.
            assert_eq!(is_own_custom(&custom).map(|t| t.name), Some(theme.name));
        }
    }

    /// Every theme of Corral's can be chosen in the settings window.
    #[test]
    fn the_settings_window_offers_every_own_theme() {
        let ids: Vec<&str> = crate::settings::ids().collect();
        for name in own_names() {
            assert!(ids.contains(&format!("theme-{name}").as_str()), "{name}");
        }
    }

    /// herdr also takes names, rgb() and "reset": Corral keeps the base colour for those.
    #[test]
    fn only_hex_colours_go_over_the_base_palette() {
        let mut p = base("tokyo-night");
        dress(&mut p, &json::parse(r##"{"subtext0":"#A0A0A8","blue":"blue","teal":"rgb(1,2,3)","overlay0":"reset","surface1":"#fff","red":"#gggggg"}"##).unwrap());
        let was = base("tokyo-night");
        assert_eq!(p.get("muted").str(), Some("#a0a0a8"));
        for k in KEYS.iter().filter(|k| **k != "muted") {
            assert_eq!(p.get(k).str(), was.get(k).str(), "{k}");
        }
    }
}
