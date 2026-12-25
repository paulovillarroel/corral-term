# Corral's concepts

The model behind Corral, in short: what each part is, how the parts relate, which names you can build on, and where each thing is kept. The full page, with a diagram and links, is `site/docs/concepts.html` in Corral's folder (`corral --version` prints it), or https://corral-term.dev/docs/concepts.html.

## The parts

| Concept | What it is | How you reach it |
|---|---|---|
| herdr workspace | herdr's own space of tabs and panes. Corral keeps its state for each one by herdr's id. | herdr |
| Layout | Corral's panes in a herdr tab labelled `corral`, at most one per workspace. | `corral layout`, `corral close` |
| Panes | Agent (no label), `corral:script`, `corral:r` or `corral:python`, `corral:vars`, optional `corral:shell`. What isn't in view waits in a hidden tab, "corral (hidden)", and keeps running. | `corral toggle`, `corral switch` |
| Console | A pane where R (on Ark by default) or Python (IPython through uv) runs with Corral on. One R and one Python per workspace; one in view. | `corral context --json` |
| Session | One R or Python process with Corral on. Its folder, `~/.local/state/corral/sessions/<id>/`, holds `meta.json` and `vars.json`; the id is the pane's herdr id and the pid (`w1-p3-162502`). A new one after each restart; the folder goes when the console ends. | `corral context --json` (`session`) |
| Sensitive session | A session marked stricter: every request asks, and output is never `full`. `corral_sensitive()`, or a project whose profile is `sensitive`. | `corral context --json` (`sensitive`) |
| Language | Of a request: `r`, `python` or `sql`. SQL runs on DuckDB in the console in view; its result lands as `sql_result` or the `-- name:` given. | `corral eval --lang` |
| Objects | What the session holds: name, kind (`data`, `value`, `function`, `plotobj`, `other`), class, preview, size. No preview for values that look like secrets. | `corral vars --json` |
| Tables, plots | `View()` opens a table in the terminal viewer or Mirador; nothing is stored. Plots go to Mirador; you get each new one as a PNG. | `View()`, `corral eval --replace` |
| Mirador | Corral's browser view for plots and tables, on `127.0.0.1` with a token. | `corral mirador --url` |
| Checkpoint | A copy of a session's objects, packages and newest 30 plots; the next console in the same project gets them back after a crash. Removed when the user closes the console. | the `checkpoints` setting |
| Document | A Quarto or R Markdown file (`.qmd`, `.Rmd`) with code in chunks (`{r}`, `{python}`, `{sql}`); the user's keys run chunks in the consoles. | the script pane |
| Preview | Quarto's rendering of a document in the user's browser, rendered again after each save the rules let through; one per workspace, in a tab named `quarto`. | `corral preview FILE`, `--stop` |
| Render | The finished document (HTML, PDF, Word…) Quarto writes next to it, or in the project's output folder. Like the preview, it runs the document's code under the folder's rules and goes in the audit log (`preview`, `render`). | `corral render FILE [--to FORMAT]` |
| Script draft | A scratch file in the script pane, one per language, in the project's `.corral/`, deleted when the editor closes unless saved. | `corral script --read`, `--write`, `--save` |
| Sending code | The user's keys and palette run code with `corral send`: no rules, no audit line. It refuses agents. | (not for you) |
| Agent | You, or any program in a herdr pane that runs Corral's commands. herdr recognizes which agent is in a pane. Its own shell commands go through its own permissions, not Corral's rules (at the end of each turn the audit log records, as `outside`, those that ran R, Python or DuckDB and the data files it opened itself): it asks first, runs them past a reviewer or sandbox of its own (Claude Code's auto mode, its default; Codex's sandbox) or runs them unchecked (`--dangerously-skip-permissions`, `--yolo`, opencode's default); the user sees the last two in the border of the agent pane the layout opens ("auto mode", "workspace-write mode", "doesn't ask permission"), not in other panes such as `corral:shell`: `corral context` lists every pane that runs an agent. | `corral context --json` (`agents.panes`) |
| Request | Code you send with `corral eval` to one session. One queue per console. Exit codes: 0 ran, 1 error, 2 busy or out of time, 3 not allowed. | `corral eval`, `--check` |
| Job | A script or code run in an R or Python of its own, apart from the consoles, with `corral run`: none of the session's objects, the same rules, its exit code as the script's (3: not allowed). At most three at once, the rest wait. `--keep NAME` saves an object as it ends, and `corral_kept("NAME")` brings it to the console of its language until that closes. | `corral jobs --json`, `corral jobs show ID`, `corral jobs stop ID` |
| Rules | Access (`agents`: `balanced`, `ask`, `on`, `off`) and output (`agent_output`: `full`, `review`, `structure`) for each session, from the global settings, the project's profile and the session's mark; the stricter wins. | `corral context --json` |
| Security profile | A named pair of rules: `open`, `balanced`, `standard`, `sensitive`; any other mix is `custom`. A project folder can have its own, which only tightens. | `corral profile --json` |
| Risk classifier | What `balanced` reads to decide: each finding has a kind (`deletes`, `files`, `system`, `network`, `packages`, `secrets`, `exports`…); high-risk ones ask, everyday ones (a file written, rows dropped, a sample, a model or test) are only noted, and you hear them after the request. | the popup's reason, `corral audit --noted` |
| Approval popup | The question to the user when the rules say a request asks: run, refuse, or refuse with a reason for you. No answer in 5 minutes: nothing runs. | |
| Allowance | What the user allowed on the popup, for the rest of the session or, when it is named exactly, for the project: overwriting files (`files`), or the same thing found again (`dynamic: sys.source (functions/canal.R)`, while that script doesn't change). | `corral context --json` (`allowed`) |
| Measured facts | What Corral measures about a request that ran, not taken from your word: tables' shape changes, the files written with their SHA-256 (the project's, and those in shared folders the session names), warnings, random numbers drawn with or without a seed set in the session, packages and versions. You hear names, shapes and sizes. | the lines after a request, `corral audit --changes` |
| Check | A `stopifnot()` or `assert` your request ran, recorded with its label and whether it held. The first 100 are listed, the rest counted, the last failed one always listed. With restricted output a failed one comes by its label only. | `corral audit --checks` |
| Audit log | One line per agent request: code, rules, decision (`ran`, `refused`, `not approved`, `blocked`, `not run`; `ended`, a second line with the same `request`, for code that outlived the `corral eval` waiting for it and for every job), why it asked, what was noted, the measured facts and the checks, its `project` (the console's folder as `~/…`) and `session`; also what agents ran outside Corral (`outside`, at the end of a turn), your verifications, each review and each decision on an approval to go out. Across weeks or projects, when the user asks: read `~/.local/state/corral/audit.jsonl` into their session with `corral eval` (DuckDB `read_json_auto(path, format = 'newline_delimited', union_by_name = true)`, or `jsonlite::stream_in`) and filter by `project`. | `corral audit --json`, `--noted`, `--checks`, `--changes`, `--script` |
| Verification | A rerun of a script from scratch in a copy of its project and a fresh R or Python, apart from the user's consoles. Results: `verified`, `differs`, `failed`, `unverified` (never a pass). Exit codes: 0 verified, 1 differs or failed, 2 unverified, 3 not allowed. Judged by the project folder's rules, except what stays in the copy. | `corral verify SCRIPT` |
| Receipt | What a verification found, in `~/.local/state/corral/verify/<id>.json`: the script's SHA-256, the project's files, each file written with its SHA-256 and how it compares, checks, warnings, seed, packages. | the report `corral verify` prints |
| Review | A second agent's look at the decisions in a verified script, with clean context: it gets only Corral's record (the script, the decisions Corral found in it, what the run measured, no values), gives each decision a verdict (holds, doubtful, wrong, can't tell) and proposes checks that Corral runs from scratch. Evidence for the user's decision, kept in `~/.local/state/corral/verify/review-<id>.json`. It runs before your `corral approve` reaches the user, unless `approval_review` is off; only the user starts one otherwise. Your turn gets one too, at its end, when what you ran with `corral eval` did more than look at the data (`turn_review`): its concerns come back to you as a message starting `[corral] Corral reviewed this turn`. | the lines before your approval's popup |
| Decisions | What the user decided about the analysis, one dated line each, in the project's `DECISIONS.md` (git versions it). `corral decide "…"` asks them to confirm one in a popup (exit 3: it isn't so) and adds it; both reviews get the file whatever its age, and code that goes against a decision is a problem there. | `corral decide` (lists them) |
| Approval to go out | The user's decision that a verified script's results may go out, held to the SHA-256 of every project file (not tools' folders: `.git`, `renv`, `.venv`…) and to each link's target. Only the user approves; your `corral approve` asks them in a popup (exit 3: not yet), after a second agent's review. It no longer holds when a file changes or a later verification fails; `--status` also names the R or Python and packages its verification ran with that are another version now (`packages_changed`), which doesn't void it. | `corral approve SCRIPT`, `corral approve --status --json` |
| Settings | The user's choices in `~/.config/corral/config.json`, changed in the settings window (a tab for each group) or with `corral config`. `agents`, `agent_output`, `audit_days`, `audit_forward` and the profiles are the user's controls over you. | `corral settings --json`, `corral config` |
| Palette | Every action and shortcut, with ids `herdr:<action>` and `editor:<action>` and their keys; its entry "Settings" opens the settings window. | `corral keys --json` |

## Relations

- A herdr workspace holds at most one layout; a layout arranges the agent, script, console and variables panes, and keeps one script draft per language.
- A console runs one session at a time; a session holds objects and plots and has at most one checkpoint.
- An agent sends any number of requests; each runs in exactly one session, queued per console.
- The global settings, the project's profile and the session's mark make one set of rules per session; the rules judge every request, before it runs and again where the session ended up.
- A request may wait in one approval popup, and is recorded as one audit line, with its measured facts and checks.
- A script can be verified any number of times; each verification writes one receipt. An approval to go out holds one verified receipt, every project file by its SHA-256 and each link by where it points; a changed file or a later failed verification voids it until the script is verified and approved again.
- A document holds chunks; a workspace runs at most one preview; an agent's preview or render is judged by the rules of the document's folder, may wait in the approval popup and is recorded in the audit log. A `quarto render` in your own shell is outside the rules.

## What you can rely on

Stable: the commands and options (`corral --help`), the exit codes of `corral eval`, `corral verify` and `corral approve`, the JSON of `context`, `vars`, `profile`, `keys`, `audit` and `approve --status`, the settings and their values, the profile names, the pane labels, the palette ids, `corral_sensitive()`, `View()`, `sql_result`, `-- name:`.

Internal, and can change between versions: commands that start with `_`, the files of a request, `layout.json`, `sizes.json`, `drafts.json`, the checkpoints, the fields of receipts and approval files, and the other state files. Read them only to understand Corral; never write them. Use the commands.

## Where things are kept

- `~/.local/state/corral/`: `sessions/`, `checkpoints/`, `audit.jsonl`, `layout.json`, `sizes.json`, `drafts.json`, `history-r.jsonl`, Mirador's files, `requests/` (setting requests, previews and renders waiting for the user), `previews.json` (each workspace's preview), `verify/` (receipts, run logs and approvals to go out), Ark's files, and the installer's records.
- `~/.local/share/corral/`: Ark and Corral's copies of Fresh, DuckDB and Air (`tools/`).
- `~/.local/share/corral-term/` (or `CORRAL_DIR`): Corral itself, with these docs in `site/docs/`.
- `~/.config/corral/`: `config.json` and `palette.json`.
- The project's `.corral/`: the script drafts.
