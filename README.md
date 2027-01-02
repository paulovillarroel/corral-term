<h1 align="center"><img src="site/assets/readme.webp" width="880" alt="Corral"></h1>

<p align="center"><b>An agentic Data Science IDE that opens in milliseconds.</b><br>
A terminal-native data science workspace for R, Python and SQL: you and your AI agent share one live session;<br>
the agent does the work, you direct and decide, and by default it asks only before what is high risk.<br>
Built for sensitive data. Written in Rust. DuckDB for your data.</p>

<p align="center">
  <a href="https://corral-term.dev/">Website</a> ·
  <a href="https://corral-term.dev/#film">The film</a> ·
  <a href="https://corral-term.dev/docs/">Documentation</a> ·
  <a href="https://corral-term.dev/docs/concepts.html">Concepts</a> ·
  <a href="https://corral-term.dev/docs/architecture.html">Architecture</a>
</p>

<p align="center"><img src="site/assets/shots/hero.webp" width="860" alt="Corral in herdr: Claude Code on the left, after running code in the R console with corral eval; on the right, the script, the R console and the variables"></p>

- **Script, console, variables, tables and plots** in a [herdr TUI](https://herdr.dev/tui/) workspace: R on [Ark](https://github.com/posit-dev/ark), Python in IPython.
- **Big tables at once.** `View()` saves the table as Parquet and asks DuckDB only for what's on screen: ten million rows take about a second to save with nanoparquet, then 10 to 30 ms a screen, and a hundred million under a tenth of a second a screen.
- **SQL in your session.** In a `.sql` file, <kbd>Ctrl</kbd>+<kbd>R</kbd> runs a query on DuckDB in the R or Python console: your data frames are its tables, and the result is a data frame you keep working with.
- **Quarto and R Markdown.** Chunks run in your live session, in R, Python or SQL, and the palette previews a document in the browser, renders it and opens its HTML ([Quarto](https://corral-term.dev/docs/quarto.html)).
- **Agents in your session.** Corral is the harness between your agent and your live session: the agent runs code in your console with `corral eval`, guided by an [Agent Skills](https://agentskills.io) skill, within rules you set ([the agent harness](https://corral-term.dev/docs/harness.html)). By default (`balanced`) the agent works without stopping you, and only what is high risk waits for your yes: deleting files or changing ones that were there before the session, system commands, the network, installing or removing packages, credentials, data sent out by the clipboard or email, code Corral can't see, ending or clearing the session, and SQL that changes or deletes existing data; everyday steps run, and the audit log notes them. It finds these by reading the code and matching calls by name, so it is a convenience, not a barrier: a call it doesn't know by name, or code written to hide one, can get past it, and when every request should wait for you, use the `standard` or `sensitive` profile. And `a` on the popup allows overwriting files for the rest of the session ([Security](#security)).
- **Results checked before they go out.** `corral verify` reruns the script that makes a table, a figure or a model from scratch, in a copy of the project and a fresh R or Python, and keeps a receipt; a second agent with clean context reviews the script's decisions (`corral review`), as it reviews what your agent ran at the end of each of its turns, before it answers you, from another provider than your agent's if you choose ([the second agent's review](https://corral-term.dev/docs/review.html)); and `corral approve` records your decision that the result may go out, held to the SHA-256 of the project's files (not R's history and saved workspace, tools' folders such as .git or renv, nor what is inside a linked folder), which an agent can only ask you for ([before it goes out](https://corral-term.dev/docs/harness.html#before-it-goes-out)).
- **Supervise from the record.** The agent does the work and you direct it from evidence, not from its account: every request that reaches your session is in a local audit log, with its project, the code, what Corral found risky, whether it asked you and what you answered, and, at the end of each turn, what the agent did on its own, outside Corral, with R, Python, DuckDB or your data files. `corral config audit_forward otlp` also sends each line to your OpenTelemetry collector, for Grafana, Datadog or the backend you use, and with Claude Code's tracing on (in beta) each request through `corral eval` sits under the tool call that ran it ([Observability](https://corral-term.dev/docs/observability.html)).
- **Built for sensitive data.** In a sensitive project your agent learns whether its code worked and the shape of your objects, not their values, and each request waits for you to read its code, since an error's first line could still carry one. On a shared server, other users can't read your sessions; turning checkpoints off deletes the copies of your objects; everything the installer downloads is checked before it is used ([Security](#security), [threat model](https://corral-term.dev/docs/threats.html)).
- **Your work survives a crash.** If R or Python crashes, the next console gets back the objects, the packages and the newest 30 plots, and says why R ended and what was running ([what survives what](https://corral-term.dev/docs/consoles.html#survives)).
- **Light.** R ready in 0.51 s and 174 MB in use (199 MB counting herdr), against 13.3 s and 3.2 GB for Positron ([how it was measured](https://corral-term.dev/docs/performance.html)).

## Install

### What you need first

| You need | How to get it |
|---|---|
| Linux x86_64, macOS (Apple silicon or Intel), or Windows with WSL | On Windows: `wsl --install` in PowerShell, then do everything inside Ubuntu. On a Mac, nothing more. |
| `curl` and `tar` | Ubuntu and macOS have them; otherwise `sudo apt install curl tar`. |
| [herdr TUI](https://herdr.dev/tui/) 0.9.5 or newer | herdr's terminal version, not the Herdr App. If it's missing, the installer installs it, and if it's older, updates it with `herdr update`. |
| R, if you use it, with the `jsonlite` package | Optional: R, Python and SQL are on equal footing, and without R Corral works in Python and SQL. Without R, the installer asks once whether to install it with [rig](https://github.com/r-lib/rig), Posit's R installation manager: R's current release for the whole system, where Positron, VS Code and RStudio find it, with pak and Posit's repository (your password, once). An R you already have is the one Corral uses. The installer puts jsonlite and httpgd, for the plots, in your R library with pak. |

Optional: an agent (Claude Code, Codex, Antigravity, Gemini CLI, opencode…; the layout opens the first one installed, and the settings window chooses another), [uv](https://docs.astral.sh/uv/) for the Python console (the installer brings it when it's missing), the R package `rlang`, and [lazygit](https://github.com/jesseduffield/lazygit), which the palette opens in the folder of the pane you are in once you install it.

### One line

```bash
curl -LsSf https://corral-term.dev/install.sh | sh
```

The installer downloads the latest published version, says which, and checks its SHA-256 before opening it and, if you have the GitHub CLI, its [build provenance attestation](https://corral-term.dev/docs/install.html#how-the-download-is-checked); it never falls back to unreleased code. It prints a checklist of everything above and, for anything missing, the command that fixes it; if something required is missing it stops without changing anything. Then it:

- puts `corral` (already compiled) in `~/.local/bin`, and downloads its own copies of [Fresh](https://getfresh.dev), [DuckDB](https://duckdb.org), [Air](https://posit-dev.github.io/air/) and Ark, the versions it was tested with, each checked against a SHA-256 written into Corral's code; Corral runs these even when you have your own, so updating yours doesn't change Corral; installs the R packages nanoparquet (and duckdb with DBI, where they come already compiled) in your R library, and with uv puts the Python console's packages (IPython, cloudpickle, pyarrow, duckdb) in uv's cache;
- links Corral's plugin and shortcuts into herdr, one line into `~/.Rprofile` (it only acts in Corral's consoles), Corral's settings into Fresh, the agent skill into `~/.agents/skills`, `~/.claude/skills` and, with Gemini CLI, `~/.gemini/skills`, and hooks into Claude Code, Codex, Antigravity, Gemini CLI and opencode (a plugin there) that tell them when Corral is open and review a turn at its end;
- backs up every file it touches (`*.before-corral-DATE`), and uses `sudo` only for rig to install R and, on Linux, for pak to install the system libraries R's packages need: at a terminal after you say yes, without one only where `sudo` needs no password ([when it uses sudo](https://corral-term.dev/docs/install.html#sudo)).

R packages are installed with [pak](https://pak.r-lib.org), which the installer adds to your R first when it's missing. They come from Posit's package manager as it was three days ago, so none is newer than 72 hours; if R already uses a repository that isn't a public one, such as an institution's mirror, the installer uses that one, and `CORRAL_R_REPOS` names the repositories yourself ([where R packages come from](https://corral-term.dev/docs/install.html#what-the-installer-brings)). In a project with renv, the consoles keep the project's library and versions, and load Corral's packages from yours only when the project doesn't have them ([projects with renv](https://corral-term.dev/docs/consoles.html#renv)).

`sh -s -- --check` at the end of the line only checks. `corral update` installs a newer version when there is one, `corral update --previous` goes back to the one you had, and `corral uninstall` takes Corral out again, leaving your settings and sessions. When it finishes or stops, and when Corral is uninstalled, it sends one anonymous ping (version, system, country and the tools it found, in categories; no IP) to count installs, and opening the workspace sends one a week at most to count the installations in use; `corral config telemetry off` or `CORRAL_NO_TELEMETRY=1` turns both off. Details: [Install](https://corral-term.dev/docs/install.html).

### Then

In a project folder, type `corral`: herdr opens with your agent, the script, the console (R or Python, as the project is) and the variables, and a `terminal` tab with a shell (inside herdr, <kbd>ctrl+b</kbd> <kbd>a</kbd> does the same). <kbd>Ctrl</kbd>+<kbd>R</kbd> runs a line, <kbd>ctrl+b</kbd> <kbd>y</kbd> switches to Python, <kbd>ctrl+b</kbd> <kbd>space</kbd> lists every shortcut. [Quick start](https://corral-term.dev/docs/quickstart.html).

## Performance

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="site/assets/charts/vs-editors-dark.svg">
  <img alt="Corral, Positron and Cursor: ready in 0.51 s, 13.3 s and 12.9 s; 174 MB, 3.2 GB and 2.5 GB of memory; 0.46%, 13.9% and 8.9% of one core at rest" src="site/assets/charts/vs-editors-light.svg" width="760">
</picture>

Same machine and project, R in WSL: Positron as a full desktop IDE (two runs) and Cursor without an R extension (five starts), their best runs against Corral's worst. <kbd>Ctrl</kbd>+<kbd>R</kbd> to the result in your console takes about 5 ms. Method and the numbers for each piece: [Performance](https://corral-term.dev/docs/performance.html).

## How it is built

Corral is a thin layer of Rust between herdr and the engines that do the heavy lifting:

```mermaid
%%{init: {"theme": "base", "themeVariables": {"primaryColor": "#ecdaba", "primaryTextColor": "#120d19", "primaryBorderColor": "#120d19", "lineColor": "#8f63fa", "clusterBkg": "#794af1", "clusterBorder": "#120d19", "titleColor": "#fff4e0", "edgeLabelBackground": "#ecdaba"}}}%%
flowchart TB
  subgraph herdr["herdr TUI: your terminal workspace"]
    agent["Agent<br/>Claude Code, Codex…"]
    script["Script<br/>Fresh + Corral plugin"]
    console["Console<br/>R or Python"]
    vars["Variables"]
  end
  corral["corral: one Rust binary, no dependencies<br/>layouts · send / eval · viewers · Mirador's server · installer"]
  herdr <-->|"herdr's socket (JSON)"| corral
  corral --> ark["Ark<br/>R kernel, over ZeroMQ"]
  corral --> ipython["IPython<br/>project's uv environment"]
  corral --> duckdb["DuckDB<br/>queries Parquet page by page"]
  corral --> mirador["Mirador<br/>plots and tables in the browser"]
```

- **Code:** <kbd>Ctrl</kbd>+<kbd>R</kbd> runs `corral send` and agents run `corral eval`; both type into your live console, so you see every line run. After each command the session writes its variables for the variables pane.
- **Tables:** `View(df)` writes a temporary Parquet file and the table viewer asks DuckDB only for the rows on screen; <kbd>m</kbd> opens the same file in Mirador.
- **Plots:** httpgd (or its Python twin) draws them, and Mirador shows each one about 80 ms later.

| Technology | What it does in Corral | Written in |
|---|---|---|
| [herdr TUI](https://herdr.dev/tui/) | The terminal workspace: panes that survive closing the window | Rust |
| `corral` | Layouts, sending code, `corral eval`, variables pane, table viewer, palette, Mirador's server, installer | Rust, no crates |
| [Ark](https://github.com/posit-dev/ark) | R kernel and language server (Positron's) | Rust |
| [Fresh](https://getfresh.dev) | Script editor, with Corral's plugin | Rust (plugin in TypeScript) |
| [DuckDB](https://duckdb.org) | Queries the tables `View()` opens, and runs SQL in your session | C++ |
| [httpgd](https://github.com/nx10/httpgd) | R's graphics device that Mirador reads | R / C++ |
| [uv](https://docs.astral.sh/uv/), IPython, [ty](https://github.com/astral-sh/ty), [Ruff](https://docs.astral.sh/ruff/) | The Python console, completion and formatting | Rust / Python |
| [Air](https://posit-dev.github.io/air/) | Formats R on save | Rust |

The repository: `rs/` is `corral`; `r/` and `py/` run inside your R and Python sessions; `fresh/` is the editor plugin; `herdr/` the herdr plugin; `mirador/` Mirador's page; `skills/` the agent skill; `site/` the website and documentation; `lib/` files `corral` uses from its installed copy (lintr's and VisiData's settings, the notices and window focus on Windows); `bench/` the benchmarks of the table viewer and of `corral review`; `api/` the install and use counter on Vercel. More in [Architecture](https://corral-term.dev/docs/architecture.html).

## Observability

Working with an agent is fast because you don't watch every step, and that only holds if you can see afterwards what it did. Corral keeps the record, and you choose where to read it:

- **On your machine.** `corral audit --summary`, `--noted`, `--changes` and `--script` sum up what ran in a session. The log itself, `~/.local/state/corral/audit.jsonl`, keeps one JSON line per request for 90 days, each with its project: a table for SQL, R or Python, or for your agent to analyze in your session ([Analyze the log](https://corral-term.dev/docs/observability.html#analyze)).
- **On a dashboard, optional.** Corral's dashboard for Grafana, on your machine: what ran, what asked you and why, what was refused and what the agent ran outside Corral, across days and projects, and, with Claude Code, each request inside the agent's trace. It is a recipe of four files and one Docker command, which you run once; Corral doesn't install, start or need Docker. It listens on 127.0.0.1 only, with Grafana's usage reports off, and takes about 1 GB to download and 650 MB of memory while it runs ([On your machine](https://corral-term.dev/docs/observability.html#local)).
- **In your observability stack.** `corral config audit_forward otlp` sends each new line as an OpenTelemetry log record to a collector on your machine, which sends it on to Grafana, Datadog, Honeycomb or Elastic. Corral writes the record itself and curl sends it: no library, off by default, and with the sensitive profile only to a collector on your machine.
- **Inside the agent's trace.** With Claude Code's tracing on (in beta), each request through `corral eval` carries the trace of the tool call that ran it, so your backend shows Corral's line under the agent's call: where the time went, and what asked you. That part is Claude Code's for now; Corral's lines arrive from any agent ([Which agents](https://corral-term.dev/docs/observability.html#agents)).

## Security

Data science runs on records about people, and agents run code in your real session. Corral keeps you in control and enforces it in its own code, whatever the agent was told:

- **What the agent may do.** `corral config agents balanced|ask|on|off`: `balanced`, the default, lets the agent work and holds a request for your approval only when it is high risk (it deletes files or changes ones that were there before, runs system commands, reaches the network, installs or removes packages, reads credentials, sends data out by the clipboard or email, runs code Corral can't see, ends or clears the session, or runs SQL that changes or deletes existing data; it finds these by matching calls by name, so a call it doesn't know by name runs without asking), in a popup that shows the exact code, why it asks, which agent asks and, when the agent gives one, its line on what the code does, marked as the agent's, where a yes also stops the same from asking: in the project when the popup names it exactly (an environment variable, an address, a call in a script while that script doesn't change), and with `a`, for the rest of the session, when the name covers more (overwriting files, or `Sys.getenv`, which covers every environment variable); a script that deletes files, run with `corral run`, stops asking for the session while the script doesn't change, and any other delete asks every time, as installing packages does; everyday steps run and the audit log notes them; `ask` holds every request. While a request waits, herdr's sidebar names the agent that asked as needing you, a question from an agent in another workspace opens its popup when you go there, and after 3 seconds your desktop shows a notice with a sound (and herdr one, if you turned its notices on). `corral audit --summary` sums up what the agents did in a session, `--noted` lists what ran without asking, and `--changes` how the data changed (rows a filter dropped, columns a join added). `agent_output review` shows you each result before the agent gets it; `structure` gives it only whether the code worked, the shape of the objects and the first line of an error, up to 200 characters, which could carry a value (keep `ask` on with it and read the code, since the agent writes it). `corral profile open|balanced|standard|sensitive` sets both in one step, for all your work or one project folder, and the stricter wins, so a project with clinical data is sensitive in every session; `corral_sensitive()` marks one session. `corral context` tells the agent the consoles and these rules before it runs anything, and `corral audit` keeps a local record of every request. All of it is in the palette too.
- **Your data on the machine.** Your sessions are closed to other users on a shared server: R talks to Corral over Unix sockets in Corral's own folder, which only you can open, every local server but one asks for a token (the editor's language server takes only its first connection, Corral's, a few milliseconds after Ark opens it), and keys come only from the system's random source. Turning checkpoints off (`corral config checkpoints off`) deletes the copies of your objects: at once for consoles that have ended, at its next command for one still open. Corral doesn't encrypt its files; for a lost or stolen machine, use the system's disk encryption.
- **The install.** Every program the installer downloads itself is checked by SHA-256 before anything uses it: Corral's package, also by its build provenance attestation (with the GitHub CLI), and Fresh, DuckDB, Air, Ark, herdr, uv and rig; what those fetch in turn (R, R's and Python's packages, system libraries) comes with their own checks. `install.sh` itself comes over HTTPS from corral-term.dev; to read it before it runs, download it first. The installer uses sudo only for R and the system libraries R's packages need, at a terminal after you say yes, without one only where sudo needs no password. Corral itself has no dependencies beyond Rust's standard library, and the release workflow's actions are pinned to a commit.
- **Where it ends.** Corral is not a sandbox: approved code can do whatever your user can, an agent with an unrestricted shell can act outside it, and what an agent reads goes to its model provider. The [Security model](https://corral-term.dev/docs/security.html) explains each control and has a setup for sensitive data; the [Threat model](https://corral-term.dev/docs/threats.html) sets them against each threat and says what is left to you.

## Problems and ideas

If something doesn't work, or you have an idea, please [open an issue](https://github.com/paulovillarroel/corral-term/issues). It helps to include `corral --version`, your system (Linux, macOS or WSL) and what `corral doctor` prints; for an installation problem, the output of the install line with `sh -s -- --check` at the end. For a security problem, report it privately instead, as [SECURITY.md](SECURITY.md) explains.

## Telemetry

For transparency: the installer sends one anonymous ping when an installation finishes or stops, and when Corral is uninstalled, only to measure how many times Corral is installed, from which countries, on what, and what keeps people out. It carries the version, the system (Linux, WSL or macOS; another when the installer stops there), whether it is a new install, an update (and the version it replaced), a stop (and which requirements were missing, by name: herdr, R…, or which check of the download failed: SHA-256 or attestation) or an uninstall, and whether it came from the published package or a clone. The pings from `corral install` (not the uninstall's, nor install.sh's) also say where Corral runs, in coarse categories: the agent (Claude Code, Codex, Antigravity, Gemini CLI, opencode, another or none), the Ubuntu or Debian release (noble…), herdr's version, R's major version (4.6) and whether uv is there, and, when an install or update finishes, which of the R packages it puts in by itself (httpgd, nanoparquet, duckdb) didn't go in; the country comes from Vercel's geolocation of the request, and the IP address is never stored. It counts installations, not people: installing again or updating counts again. Since 0.3.14, opening the workspace also sends one anonymous ping a week at most, to measure how many installations are in use: the version, the system, how long ago Corral was first installed there (under a week, a month or three months, longer, or unknown) and on how many days of the week before the workspace was opened. It carries no identifier, so a week's pings count the installations in use and none links to another; the installer says once that it exists, and nothing goes before it has (or before `corral config telemetry on`, which says it too). Besides that, Corral asks GitHub which version is the latest, at most once a day when you open the workspace, to tell you when there is a new one, and then reads the start of that version's release notes for the notice; these requests carry nothing about you, and `corral config update_check off` or the sensitive profile stops them. Corral itself sends nothing else, except a second agent's review: of a script (`corral review`, which you start or which comes before an agent's request to approve one), with the scripts it runs and what its verification measured, and of an agent's turn, at its end, with your request in your words, your latest messages before it in that conversation, and the code it ran with what Corral recorded of it. Each goes to the reviewer's model (by default the one your Claude Code uses; Google's with agy), never for a sensitive project, and `corral config approval_review off` stops the one before an approval and `turn_review off` the one of each turn ([every connection Corral makes](https://corral-term.dev/docs/security.html#network)). Working with an agent is a separate matter: whatever the agent reads (results, plots, errors) goes to its model provider, with the risks that come with using that agent; the [Security model](https://corral-term.dev/docs/security.html) explains what reaches it and how to limit it. `corral config telemetry off`, `CORRAL_NO_TELEMETRY=1`, `DO_NOT_TRACK=1` or the sensitive profile for all your work turns both pings off, and a project of the sensitive profile keeps the workspaces opened in its folder out of the weekly one; the code that receives them is [`api/installed.js`](api/installed.js).

---

Version 0.5.3 · Linux, macOS and WSL · [MIT license](LICENSE).
