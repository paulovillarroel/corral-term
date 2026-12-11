# Corral panes and keyboard shortcuts

## Panes

A Corral layout has the agent pane on the left and, on the right, the script pane (Fresh) over the console, with the variables pane below them. The layout focused on code (`corral layout --focus code`; the user opens it with `ctrl+b shift+s`, the default one with `ctrl+b a`) swaps the script and the agent: script on the left, agent over the console. The notebook layout (`corral layout --focus notebook`, "Layout: notebook" in the palette) puts the script over the console on the left and the agent over the variables on the right. Panes that are not showing (the other language's console, or the pane hidden by expanding) wait in a hidden tab named "corral (hidden)" and keep running.

| Command | Effect | Ask first? |
|---|---|---|
| `corral toggle script` | The script takes the whole right column; the console is hidden. | No |
| `corral toggle console` | The console takes the whole right column; the script is hidden. | No |
| `corral toggle both` | Script over console again, at the user's usual sizes. | No |
| `corral toggle agent` | Layout focused on code only: the agent takes the right column (instead of `script`). | No |
| `corral switch r` / `corral switch python` | The console spot shows that language (Python starts the first time). | No |
| `corral script [FILE]` | Adds the editor over the console in a layout that has none, with a new draft or that file. | Yes |
| `corral vars --json` | Reads the variables (no pane changes). | No |
| `corral vars` | Opens the variables pane as a popup over the user's screen. | Yes |
| `corral plots` / `corral mirador` | Brings the plot viewer to the front. | No |
| `corral preview FILE` / `--stop` | Quarto's preview of a `.qmd`, `.Rmd` or `.md` in the browser, in a tab named quarto; `--stop` closes it. It runs the document's code, so the user's rules apply as to `corral eval`: it may wait for their approval, and exits 3 when they refuse. What "render it" or "show it" means. | No |
| `corral render FILE [--to FORMAT]` | The finished document (HTML, PDF, Word…) written by Quarto next to the document or in the project's output folder, only when the user asks for the file; tell the user the path Quarto names. It renders the file as saved, without the editor's unsaved changes. Same rules as the preview; with results kept from you, it says only where the file went. Never `quarto render` in your own shell. | No |
| `corral open FILE` / `--html` | Opens an HTML file in the user's browser, or for a `.qmd`/`.Rmd` the HTML Quarto rendered from it (next to it, or in its project's output folder, such as `_site`); `--html`, the one the script editor shows or its file explorer selects. To show the user an HTML you made (a report, a widget saved with `htmlwidgets::saveWidget()`); it shows it to them, not to you. | No |
| `corral layout [--focus code\|notebook]` | Opens a Corral layout in a new tab; `--focus code` puts the script on the left, `--focus notebook` the script over the console on the left. With a layout already open in the workspace, it switches that one between agent first, code first and notebook in place, keeping the console, the draft and the agent. | Yes |
| `corral layout --default-sizes` | Forgets the pane sizes the user left in each layout and gives the open one Corral's. Corral remembers the sizes by itself; use this only when the user asks for the original sizes. | Yes |
| `corral close` | Closes script, console and variables; the R or Python session ends and the draft is discarded. | Yes, always |

`corral toggle` and `corral switch` change only what the user sees and can be undone with the same commands, so run them when asked. Without a value, `corral toggle` decides from the pane that has the focus (that is what `ctrl+b t` does for the user); from your pane always pass `script` (`agent` in the layout focused on code), `console` or `both`; the command refuses anything else.

## Shortcuts

`corral keys --json` lists every shortcut and action: `group`, `keys`, `description`, `id`, `runnable` (an action you can also run with its command) and `changeable`. `corral keys --list` prints the same for people. The settings aren't in it: `corral settings --json` lists each option of the settings window with its `tab`, `setting`, `command` and `in_effect`: `"active"` for what is in effect (the profile and each security setting the console in view runs by, the audit log's days, the agent, the reviewer), `"global"` for the global value when the console runs by a stricter one (its project's profile or its own sensitive mark), and `false` otherwise. Read it before answering "which key does…": the user may have changed the defaults. Don't run `corral keys` without a flag: it opens the palette in a popup over the user's screen. The palette (`ctrl+b space`) groups them by part of the IDE (layouts and panes, script editor, console, variables, tables, plots and Mirador), then security (what the agents did, from the audit log), settings and updates, and help; each description starts with its category (`Layout:`, `Editor:`, `Console:`, `Audit:`, `Update:`…), and a group's name (`security`) filters too, so you can tell the user what to type in the palette. Its entry "Settings" (`Ajustes` in Spanish) opens the settings window, with a tab for each group: agents, security, review, audit, layout, general. Don't run `corral settings` without `--json` either: it opens that window over the user's screen.

An action from the palette or a `ctrl+b` key that can't do what the user asked opens a popup with why (no document in the editor, nothing selected or copied, no plots yet), which Enter or Esc closes. If herdr can't open it (another popup still on screen), the reason goes only to herdr's log and to a toast, which herdr ships turned off. An action that works usually shows its result on screen, and some confirm it in a toast; others say so only in the log ("Quarto: stop the preview" with no preview running). When the user says one did nothing, `herdr plugin log list --plugin corral` shows what each action printed and how it ended.

The user can change one in the palette: `Tab` on it, then the new key (`Backspace` puts back Corral's). From the terminal:

```bash
corral keys --change ID KEY
corral keys --reset ID
```

- `herdr:<action>` (keys used in any pane): `KEY` is what comes after `ctrl+b`, like `t`, `shift+k` or `space`, or the whole shortcut (`"ctrl+b t"`). herdr takes it at once.
- `editor:<action>` (keys in the script pane): `KEY` is the whole shortcut, like `ctrl+e`, `f6` or `ctrl+shift+enter`. The user has to close the editor with `Ctrl+Q` and open the layout again.
- An action with no key yet (`keys` empty, like `herdr:r-version`) gets one the same way.
- Keys with other IDs (the R console's, the variables pane's, the tables' and Mirador's) are part of Corral and can't be changed this way.

The command refuses keys herdr already uses (`ctrl+b ?` lists them) and keys another shortcut has. Tell the user what it said; add `--force` only if they agree to take the key from the other shortcut. Corral remembers the keys it changes, so they stay when Corral updates; `--reset ID` gives a shortcut back Corral's key.

The files behind it, for reference: herdr's bindings are in `~/.config/herdr/config.toml` (`[[keys.command]]`), the editor's in `~/.config/fresh/config.json` (`keybindings`). Use `corral keys --change` instead of editing them.

## Where the user finds them

- `ctrl+b space`: the searchable list; Enter runs an action, or presses a key of the editor, the R console or the variables pane in that pane.
- In Mirador: `?`.
- In the editor: `Ctrl+P`, then "Corral: keyboard shortcuts".
- `ctrl+b ?` shows herdr's own keys (panes, tabs, workspaces).
