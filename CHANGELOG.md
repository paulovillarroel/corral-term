# Changelog

What changed in each version of Corral. The release workflow publishes each version's section as its release notes on GitHub, so add one here before you tag a version.

## Unreleased

- **Corral describes the balanced profile as it works.** Three places still listed what asked before 0.3.8: the notice of `corral profile balanced`, what `corral context` (the palette's "What your agent sees") says agents may do, and the notice of `corral config agents balanced`. They said a request waits for your approval when it writes files, changes the working folder, removes objects, drops, imputes or samples data, or is SQL that isn't a query, which balanced only notes for the audit log. They now name what asks: deleting files or changing one that was there before the session, system commands, the network, packages, credentials, sending data out, code Corral can't read, ending the session or clearing all its objects, and SQL that changes or deletes existing data, writes a file, attaches a database or installs an extension ([The balanced profile](https://corral-term.dev/docs/profiles.html#balanced)).
- **Overwriting a file from before the session asks also when R builds its path.** Under balanced, `write.csv(d, file.path("data", "raw.csv"))` or `readr::write_csv(d, here::here("data", "raw.csv"))` over a file that was there before the session ran without asking: the check read only paths written as a string. It now reads them as it reads the scripts `source()` runs: a string, `file.path()` or `here()` of strings, or a `for` loop over strings ([The balanced profile](https://corral-term.dev/docs/profiles.html#balanced)).

## 0.3.10

Go back to the version you had with `corral update --previous`; herdr's sidebar names the agent that waits for your answer; the script pane's border shows the git branch; the variables pane keeps up while you hold a key; and the docs add a Concepts page, for people and agents, and a diagram of when each profile asks.

- **Back to the previous version.** If a new version breaks something you need, `corral update --previous` installs again the one the last update replaced, with the install line and its checks, and that version brings back its copies of Fresh, DuckDB and Air (a newer Ark or uv stays); `corral update` brings the latest back. `corral update` and `--previous` now say an install didn't finish when the download failed, instead of reporting success. The palette lists "Update: back to Corral X, the version you had before" only after an update ([going back](https://corral-term.dev/docs/install.html#previous)).
- **When a request waits for you, in a diagram.** The security profiles page opens its table of what each profile allows with a diagram: an agent's request runs at once in `open`, waits for your approval in `standard` and `sensitive`, and in `balanced`, the default, waits only when it is high risk (deleting files or overwriting ones from before the session, system commands, the network, packages, credentials, data going out, code Corral can't see, ending the session, SQL that deletes or changes rows). It also shows what the popup offers, that nothing runs after 5 minutes without an answer, and that in `balanced` the `a` key allows overwriting files for the rest of the session.
- **The script pane's border shows the git branch.** In a git repository, it reads "script · branch: main", follows a branch changed in a shell or by your agent within a second, shows the commit when you are on no branch, and keeps the pane's name outside a repository. Corral reads it from the repository's files, without running git ([Script editor](https://corral-term.dev/docs/editor.html#branch)).
- **The variables pane keeps up while you hold a key.** Its once-a-second look at what changed elsewhere (the data, the profile, the borders) waited until the keys stopped, so holding an arrow down left them as they were; it now runs while keys arrive too.
- **herdr names the agent that waits for your answer.** While an agent's request waits in its popup, herdr's sidebar names that agent as needing you ("claude · needs you"), and its own name comes back as soon as you answer, also when the popup ended some other way. Before, the sidebar showed only that the agent was working. The state icon beside it stays herdr's own. `approval_notice off` leaves only the popup, as before ([When a request waits](https://corral-term.dev/docs/profiles.html#notice)).
- **A map of Corral, for people and agents.** The new Concepts page names what Corral is made of (the layout and its panes, consoles and sessions, objects, plots and checkpoints, the script draft, an agent's requests, the rules, profiles, approval and the audit log), how the parts relate, which of its names agents can rely on, and where each thing is kept, with an anchor for each concept. Corral's skill gets the same model in short, and the site gets an `llms.txt` that points agents to it ([Concepts](https://corral-term.dev/docs/concepts.html)).
- **The skill's advice matches the balanced profile.** It tells agents to keep high-risk steps (deleting or overwriting files, packages, the network) in requests of their own, where it still listed writing any file and dropping rows, which balanced only notes; it lists exit code 3, the palette word that finds the profile's entries, and the docs pages it left out.

## 0.3.9

Mirador opens again from the variables pane, also while you search it (Ctrl+O); the palette says where a pane's key works; and the editor's keys stay with the focus, with the palette and the docs saying how to move it between the file explorer and the code.

- **`m` opens Mirador again.** Sending a table to Mirador (`m` in the variables pane, `View(x, mirador = TRUE)`) brings its window forward when it is already open, behind other windows, instead of leaving the table where you can't see it. After you closed Mirador, `m` opened nothing for up to half a minute: the closed page still counted as open. It now stops counting as soon as its window closes. While you search the variables pane (`/`), `m` is a letter of the search, so **Ctrl+O** opens the selected table in Mirador there (Ctrl+M can't: a terminal sends it as Enter); it works outside a search too.
- **The editor's keys work where the focus is, and the docs say how to move it.** A script you only preview from the editor's file explorer, with the arrows or a click, leaves the focus in the explorer, where F5 does nothing and Ctrl+R refreshes the explorer, so the script didn't run until you went through the editor's palette. The keys stay with the focus; Corral's palette now has "Switch between the file explorer and the code" (Ctrl+E) and "From the file explorer back to the code" (Esc, or a click on the code), and the Keyboard shortcuts page says how the focus moves and how to tell where it is. It also explains the editor's palette, which shows one key per action cut short ("Ctrl+Shift+E" for run file is Ctrl+Shift+Enter), and that Windows Terminal keeps Alt+Enter for full screen ([Script editor](https://corral-term.dev/docs/keys.html#focus)).
- **The palette says where a key works.** Many palette entries are keys of a pane or a window, such as `m` in the table viewer, and Enter did nothing on them, without a word. Selected, the line at the bottom now says where the key works ("m works in the table viewer (View), not from here"). To open Mirador from the palette, run "Mirador: open it in the browser" (`ctrl+b shift+m`). The variables pane's entry lists Ctrl+O too.

## 0.3.8

The balanced profile asks only for what is high risk, and reads the scripts and documents a request runs before it decides; `corral audit --noted` and `--changes` show what agents did without asking and how the data changed; R's packages come compiled on any Linux and keep to the three-day snapshot with R from rig; and the docs add the tested systems, a clean reinstall, what each profile allows and critical thinking with agents.

- **What the balanced profile covers, said plainly.** It covers what an agent does in ordinary analysis work, its honest mistakes included, within the limits the page lists (a file named after `setwd()` in the same request isn't checked, for one), and doesn't try to catch code written on purpose to get past it; new cases are added from what real use shows. The Security profiles page says so, and points to `standard` and `sensitive` when that isn't enough ([The balanced profile](https://corral-term.dev/docs/profiles.html#balanced)).
- **The balanced profile asks only for what is high risk.** A popup now takes your attention only when a request deletes files, changes or moves a file that was there before the session (made before it started, so a file written over once still counts), runs system commands, reaches the network, installs packages, reads credentials, sends data out, runs code Corral can't see, ends the session or clears all its objects, or is SQL that deletes data or reaches files and extensions. Everyday steps that used to ask now run, and the audit log notes them under the request (`noted`); `corral audit --noted`, and the palette's "Audit: what agents did without asking", list them request by request with how the data changed and the code's first line, the agent reads it for you when you ask, and `--summary` and `--script` show them too. With `agents on`, everything found is noted. What is noted: writing a new file, `do.call` and `get`, removing an object, dropping missing values, imputing or sampling, changing the working folder, creating tables. A script run with `source()` (in Python, `%run` or `runpy.run_path`), and a document rendered with `rmarkdown::render()`, `knitr::knit()` or `quarto::quarto_render()` (its chunks), are read and judged by what their code does, so running the project's own analysis doesn't ask; `runpy.run_path` and `quarto_render` with code Corral can't read now ask, as `%run` did, and a chunk in another engine (bash) asks. SQL that isn't known to be everyday asks (`FORCE INSTALL` included), as does SQL that replaces a table or updates rows (`CREATE OR REPLACE TABLE`, `INSERT OR REPLACE`, `ON CONFLICT … DO UPDATE`, also after `WITH`), and an R write to a file named `"|command"` asks as a system command, and SQL that reads a credentials file (`COPY t FROM '~/.aws/credentials'`) asks, as R and Python already did. Replaying a real session's audit log, the three requests in ten that would have asked were all `source()` of the project's own scripts; none of them asks now. The popup's `a` allows overwriting files for the rest of the session. Corral's skill follows the same rule: the agent asks you only before what is high risk or can't be undone, makes routine analysis choices itself (a few missing values dropped, a sample to explore, labels recoded) and names them in its summary, and stops to propose only the choices that change what the results mean (another question or population, a threshold picked after seeing results). The Security profiles page has a table of what each profile allows, request by request ([What each one allows](https://corral-term.dev/docs/profiles.html#allows)).
- **Uninstalling leaves no empty folders of its own.** `corral uninstall` removed Corral's files from the editor's `plugins` and `themes` folders and from the agents' `skills` folders, but left those folders behind, empty, when the installer had made them. The installer now notes the folders it makes, and uninstalling removes those once nothing else is in them, `~/.agents` with them; a folder that was there before, or that holds anything of yours, stays. An installation from before this version has no such note, so its folders stay.
- **Start over with a clean installation.** The install page says how to install Corral again from nothing: `corral uninstall`, delete the settings and sessions folders, and the install line; what stays (R, herdr, uv, the R packages) and why installing again takes seconds; and how to have R's packages installed again too. Tested in a clean Ubuntu 24.04 container ([Start over with a clean installation](https://corral-term.dev/docs/install.html#clean-install)).
- **The systems Corral was tested on.** The install page lists them: Ubuntu 22.04, 24.04 and 26.04, Debian 12 and 13 and Fedora 45 on clean systems, Ubuntu 24.04 and macOS 15 before each version, and WSL in daily use; and what isn't supported (Alpine, Linux on ARM). Troubleshooting adds the fontconfig warning the build for any Linux may print, and where install-r.log says packages came from ([Tested systems](https://corral-term.dev/docs/install.html#tested-systems)).
- **R's packages come compiled on any Linux.** Posit's package manager now compiles R packages for Ubuntu 26.04 and Debian 13, and no longer for Ubuntu 20.04 or Debian 11 and 12. The installer's list of releases was out of date: on a fresh Ubuntu 26.04 it compiled httpgd from source, which failed, and on Debian 12 every new version of a package had to compile. It now takes Posit's build for your release where there is one (Ubuntu 22.04, 24.04 and 26.04, Debian 13), and on any other Linux with glibc 2.28 or newer (Debian 12, Ubuntu 20.04, Fedora, Arch…) Posit's build for any Linux, whose packages carry the libraries they link to inside; duckdb comes compiled there too. A package from your release's build that doesn't load for lack of a system library, as httpgd on a fresh Ubuntu 24.04 or 26.04, goes in again from the build for any Linux, without `sudo`, before the installer asks for your password ([Install](https://corral-term.dev/docs/install.html#before-you-install)).
- **The three-day snapshot holds with R from rig.** rig sets each R it installs to take packages from Posit's package manager at `packagemanager.posit.co`. The installer knew that address as `packagemanager.posit.com`, took it for an institution's own mirror and kept it, so with an R from rig, the installer's included, R's packages came in their newest versions, not from the snapshot of three days earlier. On a Mac, rig also adds CRAN's archive (`cran-archive.r-project.org`), which the installer didn't know either. It now counts both of Posit's addresses and every `r-project.org` host as public.
- **duckdb isn't compiled from an institution's mirror.** When R already has repositories that aren't public, such as an institution's mirror set in R's `Rprofile.site`, the installer takes R's packages from them, and they may have duckdb only as source: on Linux the installer then compiled it during the installation, which takes a long while and can fail. On Linux it now leaves duckdb and DBI out there, as it does with `CORRAL_R_REPOS`, and the checklist shows them as optional, with the command that installs them; on a Mac it already took only duckdb's compiled build, so nothing compiles there. R says which repositories it has in the call that already looks for its packages, so the check adds no other call to R ([Install](https://corral-term.dev/docs/install.html#before-you-install)).
- **The command to install an R package yourself uses your repositories.** When an R package doesn't go in, or duckdb is left out, the installer shows a command to install it yourself. Without pak it always took the package from CRAN (`repos = "https://cloud.r-project.org"`), even with repositories of your own, where CRAN may be blocked. It now takes it from where the installer does: R's own repositories, read as the installer reads them, without your `~/.Rprofile` (an institution's mirror, without the `@CRAN@` placeholder, on which `install.packages()` stops), or the ones in `CORRAL_R_REPOS`, for pak's command too. The URLs in `CORRAL_R_REPOS` aren't written out, since one can carry a token (in its password, its query or its path): the command reads the variable ([Install](https://corral-term.dev/docs/install.html#before-you-install)).
- **Critical thinking when the agent does the work.** The Why Corral page adds a section on keeping your judgment while an agent does the analysis, after Addy Osmani's essay on the slope from offloading to cognitive surrender, and on what Corral does about it: the balanced profile brings the decisions with consequences to you, the code that ran is in your console and in the audit, the evidence is the data in your session, and a refusal carries your correction ([Why Corral](https://corral-term.dev/docs/philosophy.html#critical-thinking)).
- **What agents changed in the data.** The decisions that shape an analysis are often small and silent: rows a filter dropped, columns a join added, a table made or removed. The console now reads the shape of each data frame and matrix in R, and each DataFrame, pyarrow Table and 2-D numpy array in Python, before and after an agent's request, and the audit log keeps what changed. `corral audit --changes` lists it request by request, as counts ("sales: 10,000 → 9,412 rows (-588)"), and so does the palette's "Audit: what agents changed in the data", in a window; the script carries the same lines as comments under each request, and the summary counts them. Only shapes are read, never the data, and only for an agent's request: under a millisecond with a thousand objects, and nothing after your own commands. A value changed in place, in an object of the same shape, doesn't show ([Audit log](https://corral-term.dev/docs/security.html#audit-log)).
- **Saving the agents' script says what went in.** `corral audit --script --save`, and the palette's "Audit: save the code agents ran as a script", now say whether the file holds this session or a whole day in every console, along with where it went. The docs add that the script is the agents' part, not a reproducible analysis on its own, that a refusal's note reaches the agent's model provider (say what to do, without data), and, in the threat model, that loosening from a Corral console's pane asks too.

## 0.3.7

Refuse an agent's request saying why, and get back the code agents ran as a script you can read, rerun or keep; the balanced profile asks for calls it missed, a command from a console's pane no longer passes for your terminal, and the docs were checked against the code.

- **The balanced profile asks for calls it missed.** R's `pipe()` runs a command, and so do Python's `asyncio.create_subprocess_exec` and `create_subprocess_shell` (from `asyncio` or `asyncio.subprocess`), the `pty` module, `os.exec*` and `os.spawn*`: they now ask as system commands. `mice()` after `library(mice)` asks as imputing when the result is kept, as `mice::mice()` already did. A credential's name in one word (`PRIVATEKEY`, `access.key`) asks too, as R's and Python's own patterns already read it.
- **A console's pane isn't your terminal.** A command run from a Corral console's pane, as code in the session can start one, loosened Corral's settings (`corral config agents on`, `corral profile open`) without asking when it had a terminal, as Python's console does: it counted as you typing. It now waits for your approval in a popup, as from an agent's pane, and the audit log keeps the request.
- **Refuse, saying why.** On the approval popup, `r` refuses an agent's request and opens a line to say why ("write it under /tmp instead"); Enter sends it. The agent gets your words with the refusal, so its next request can take another way instead of trying the same again, and the audit log keeps them (`note`). `n` and Esc refuse without a note, as before.
- **The code agents ran, as a script.** `corral audit --script` gives back the code agents ran in the session of the console in view (or today's, with `--today`), in the order it ran, as an R or Python script: each request under a comment with its time, its pane and how it came to run (without asking, approved by you and why, or allowed for the session). Refused requests and ones that didn't run are only counted in its header. `--save` writes it as `agents-<date>-<time>.R` (or `.py`) in the session's folder, and so does the palette's "Audit: save the code agents ran as a script". You answer for what ran in your session; this lets you read it back, rerun it or keep it with the project.

## 0.3.6

After an update, Corral shows what's new in a popup, once; the profile, the console's language and the project's folder move to the top, in the agent pane's border; and the installer no longer takes a program it just put in place for a broken one.

- **What's new after an update.** The next time you open the workspace after an update, a herdr popup shows the release notes of every version since the one you had, newest first, once the panes are in place; it scrolls with the arrows or the wheel and closes with Enter or Esc. It opens once per update, and `corral news` (in the palette, "Help: what's new in this version of Corral") shows it again; in a terminal it prints the notes. They come from the `CHANGELOG.md` installed with Corral, so nothing is downloaded, and a new installation shows nothing. The installer now records the version an update came from ([Install](https://corral-term.dev/docs/install.html#whats-new)).
- **The session's details are at the top.** The profile in effect, the console's language and the project's folder move from the variables pane's header to the top of the layout, in the agent pane's border: "claude · profile: balanced · R 4.6.1 · ~/projects/sales". The variables pane keeps it up to date (a profile change shows in about a second) and asks herdr only when it changes; its own header is just "Variables" and the count. The bigger view (ctrl+b d) has no agent beside it and still names them in its header.
- **A program just put in place isn't taken for a broken one.** The installer checks each program it relies on by running it, and run a moment after it is written, a program can fail with "Text file busy" while another process still has it open. The installer could then take a working copy of Fresh or DuckDB for a broken one (downloading it again, or dropping its link) or misread rig's mode. It now tries again for up to about 0.6 s; this was also behind two unit tests that failed now and then.

## 0.3.5

The variables pane shows a new profile at once, Mirador's scrollbars can be seen and grabbed, and a long Python request is read for the balanced profile in step with its length; measured against 0.3.2, eval, send and View() up to 100 million rows are as fast as before.

- **A long Python request is read in step with its length.** Since 0.3.4 the balanced profile read a request's imports by looking from the start of the code for each one, and each name through every import: 5,000 lines took 20 ms. It now reads them once, in order, and looks names up directly: 4 ms for 5,000 lines, under 1 ms for 1,000, as in R. Measured against 0.3.2 on the same machine, `corral eval` (7.4–7.8 ms), `corral send` (about 2 ms, 4 ms to the screen) and the variables pane at rest are unchanged; reading a request for the balanced profile adds under a millisecond up to 1,000 lines, and about 4 ms at 5,000 ([Performance](https://corral-term.dev/docs/performance.html#agents)).
- **Mirador's scrollbars show.** A table that doesn't fit scrolls both ways, but its scrollbars were thin and nearly black on black (1.5:1), so they couldn't be seen or grabbed with the mouse. The table, the row view and the summary now get 12-pixel bars drawn by the page, which Chrome, Edge and Safari always show (never the overlay ones macOS and Windows 11 hide until you scroll), in the theme's dim colour over the panel (about 3:1); Firefox gets the same colours, and the strips thin but visible bars. A test checks every thumb's contrast against its track.
- **The variables pane follows a profile change at once.** Its header named the profile again only every 10 seconds, so right after you changed it (from the palette or `corral profile`) it still showed the old one. It now looks each second at whether Corral's settings changed, and whenever the session writes its variables, and shows the new profile in about a second.

## 0.3.4

The balanced profile reads Python's imports within each request: a function brought in by name or through an alias still asks when the same request imports and calls it.

- **The balanced profile reads Python's imports.** A function brought in by name (`from os import remove`, `from subprocess import run`), through an alias (`import os as o`, `from shutil import rmtree as rt`) or with `from os import *` is read as what it is, so deleting a file, running a command or reaching the network still asks. So does keeping one of those functions in a variable to call later (`f = os.remove`), as R's check already did. Importing alone runs nothing and doesn't ask. It reads each request on its own: a name imported in an earlier request (`from os import remove`, then `remove(...)` later) isn't known there. The check still reads the code, so code written to hide a call can get past it; `standard` and `sensitive` ask for every request.

## 0.3.3

The agent does the work and you direct and decide, without becoming the bottleneck: a balanced profile becomes the default, and only what has consequences waits for your approval, with a notice when it does and a digest of each session. New plots now reach the agent every time.

- **A balanced profile, the default for a new installation.** Approving every request made you the bottleneck without giving you more control: most of what an agent runs is reading, transforming, modelling and plotting. In `balanced` (`corral profile balanced`, or `corral config agents balanced`) the agent works without stopping you, and a request waits for your approval only when its code writes, moves or deletes files, runs system commands, reaches the network, installs packages, changes the working folder or environment, reads credentials, sends data out by the clipboard or email, hides what it runs (`eval(parse())`, `do.call`, `exec`…), removes objects or ends the session, drops, imputes or samples data and keeps the result (which can bias an analysis without anyone weighing it), or is SQL that isn't a query. Corral finds these by reading the code, comments and strings set aside, so it is a convenience, not a barrier; `sensitive` still asks for every request. The approval popup says why it asks, and the audit log keeps the reasons (or that there were none) for every request. An installation from before keeps every request asking, written into its settings, so an update never loosens your rules; `standard` is still one step away in the palette.
- **Allow writing files for the rest of the session.** An analysis writes files again and again: each plot it saves, each table it exports. When all a request asks about is writing files, the popup also offers `a` (allow, *autorizar* in Spanish), which runs it and stops asking about writing files until the R or Python session ends; `Enter` and `y` still say yes to that request only. Deleting files is now a kind of its own and, like system commands, the network, installing packages (code from someone else, so you see each one), credentials, data going out, hidden code, removing objects, choices that can bias the analysis and SQL that isn't a query, asks every time; a request that writes and also deletes asks without `a`. `corral profile` and `corral context` list what the session allows, and `corral profile --forget` (the palette's "Requests: ask again before …") asks again at once. The audit log records where you pressed `a` (`granted`) and what ran without asking because of it (`allowed`).
- **A notice when a request waits.** A popup only helps if you see it. After 10 seconds without an answer, herdr shows a notice with a sound, and your desktop shows one too: a Windows notification from WSL, macOS's, or `notify-send` on a Linux desktop. It says what kind of question it is, never the code or the result. `corral config approval_notice off` (in the palette, "Approvals: no notice, only the popup") leaves only the popup.
- **What the agents did in a session.** `corral audit --summary` (the palette's "Audit: what the agents did in this session") sums up the session of the console in view from the audit log: how many requests ran without asking, how many you approved, refused or left unanswered, how many ended in an error, what you allowed for the rest of the session, and your latest decisions, each with why it asked and its code's first line; `--today` sums up today's in every console. Each entry in the log now names its console session, and whether and why it asked.
- **The agent proposes, you decide.** Corral's skill tells the agent to stop before a change of course (another method, question or population) or a choice that can bias the results only context can judge (a filter on who is in the data, recoding, a threshold picked after seeing results, many comparisons), propose it with its effect (rows affected, before and after) and wait for your decision, and to list such choices in its summary.
- **New plots reach the agent every time.** Corral asks R's plot server (httpgd) for each new plot to hand it to the agent as PNG. httpgd at times answers in full and then keeps the connection open for seconds, and Corral waited for it to close: after 10 seconds it gave up, lost the answer, and the agent got no plot (7 of 20 ggplot plots in one measurement), so it went looking for the image on its own. Corral now reads each answer until it is whole, by its length, and goes on: 20 of 20 in the same measurement, in 5 seconds instead of 78. Mirador's own requests to the plot server, and Corral's to Mirador, read the same way. The skill also tells the agent never to search the disk for a plot that didn't come back.

## 0.3.2

uv moves to 0.13.10, which fixes a low-severity advisory, and `corral doctor` marks with `!` what you work with that is newer than the versions Corral was tested with.

- **`corral doctor` marks what is newer than tested.** What you work with and Corral can't pin (herdr, uv, R, Python, R's packages and the Python console's) is marked `!` when it is newer than the version Corral was tested with, compared by major and minor version, so a patch release doesn't count: it usually works, and it's the first place to look if something fails after an update. A line at the end says what `!` means. The tested versions are set in the code with each release.
- **uv 0.13.10.** The uv the installer brings, and the version it checks yours against, move from 0.13.9 to 0.13.10, which fixes a low-severity advisory in how uv reads wheels ([GHSA-vjvj-3m3f-fgmm](https://github.com/astral-sh/uv/security/advisories/GHSA-vjvj-3m3f-fgmm): a ZIP whose sizes disagree could hide what it holds). Corral's own uv moves on the next `corral install` or update; a uv of yours older than 0.13.10 gets the usual question to update itself.

## 0.3.1

R, Python and SQL are on equal footing: none is required, and none comes first. Anyone can install Corral from scratch: the installer brings everything, R included (through rig, with your password once), and asks only what it must. And Corral runs its own tested copies of Fresh, DuckDB and Air, so an update you make to yours doesn't change it.

- **R is optional, and the installer installs it.** Without R, Corral installs and works in Python (uv brings Python and the console's packages) and SQL (DuckDB). With a terminal, the installer asks once whether to install R (Enter says yes) and does it with [rig](https://github.com/r-lib/rig), Posit's R installation manager, in its admin mode: R's current release for the whole system, where Positron, VS Code and RStudio find it (Posit's build for your distribution in `/opt/R` on Linux, CRAN's installer on macOS), with pak and Posit's repository set up. Your password is asked once, right after the question, and the rest runs on its own (none with a rig of yours set to its user mode, which puts R in your home folder). It uses your rig if you have one, or unpacks rig 0.11.1 into `~/.local`, checked against a SHA-256 in Corral's code. Without a terminal it installs R only where `sudo` needs no password (a container, CI), and otherwise the checklist says how. An R you already have is the one Corral uses; it never adds another. Before, R was required and the installer could only point to it.
- **R packages through pak.** The installer installs R's packages with pak, putting pak in your R library first when it's missing (from pak's own repository, built for your system). On Linux pak also installs the system libraries a package needs (cairo and tiff for httpgd, which a new Ubuntu lacks) when the installer may use `sudo`: after you gave your password for R, or where none is needed. Otherwise, with a terminal, the installer asks once whether pak should install them; before, it only printed the command. So the installer now uses `sudo` for these two things: at a terminal only after a yes and your password, without one only where `sudo` needs no password.
- **A new layout starts in the project's language.** A `pyproject.toml`, `uv.lock`, `requirements.txt`, `.python-version`, `Pipfile` or `environment.yml` start it in Python; an `.Rproj`, `renv.lock` or `DESCRIPTION`, in R. With both or neither, it starts in R if R is installed and in Python if not. `corral config start` (the palette's "Layout: start with …") still makes one the rule. Before, every layout started in R unless you had set Python.
- **Every version, said.** `corral doctor` gives each program's version and where it is: corral, herdr, uv, Ark, Fresh, Air, VisiData and DuckDB; and Python as R, each with the version the console uses and its packages' (IPython, cloudpickle, pyarrow and duckdb for Python, read from uv's cache without downloading anything; httpgd, jsonlite, duckdb and nanoparquet or arrow for R). The installer names the version of what it finds and of what it puts in: corral, each R package, the Python console's Python and packages ("Python 3.14.3 with ipython 9.19.1, …"), as it already did for herdr, uv, Fresh, DuckDB, Air and Ark.
- **What Corral installed follows Corral; what you installed is yours.** The installer downloaded Fresh, DuckDB and Air only when they were missing, so its own older copy stayed after an update even when a newer Corral was tested with newer ones. Now its copies (in `~/.local/share/corral/tools`) move to the versions written in its code, the old copy removed once the new one is in place; Ark versions the console would never start are removed too. The uv Corral brings (in `~/.local/bin`, which `uv self update` can't update) is marked as Corral's and moves to the tested version too; a plain uv there without that mark, put there by hand or by an earlier Corral, is yours, and gets the question below. A program you installed yourself stays as it is and is never downgraded, and the installer doesn't update your R or Python packages. When your uv or herdr is older than the version Corral was tested with, the checklist says so, with the command that fits how it was installed (`brew upgrade uv`, `pipx upgrade uv`); as both update themselves, the installer asks once whether to update them too (Enter says yes) and runs `uv self update` and `herdr update`.
- **Fresh, DuckDB and Air: Corral runs its own tested copies.** Corral ran the Fresh, DuckDB and Air it found on the PATH, yours when you had them, so updating one outside Corral could change how Corral worked. Now, as with Ark, the installer always downloads its own copies at the versions it was tested with (even when you have yours) and Corral runs those, by a path that stays the same across versions (`~/.local/share/corral/tools/bin`): the script editor, the table viewer and SQL's DuckDB, and the Air that Fresh's configuration formats R with. Yours stay yours, untouched on your PATH, and Corral doesn't run them; `~/.local/bin` gets a link to Corral's copy only when you have none. `corral doctor` shows Corral's copy, the one it runs, and yours. Uninstalling removes Corral's copies and points R's formatter back to `air`.
- `corral doctor` shows a missing R as optional, the installer's closing lines name "the console (R or Python, as the project is)", and the docs no longer say "R first".

## 0.3.0

Corral runs on macOS, on Apple silicon and on Intel, installed by the same line as on Linux and WSL, and the three give the same experience. The installer runs on its own: it brings everything it can without questions and guides what it can't. Mirador opens in your default browser everywhere, and a new key runs an unfinished line in any terminal.

- **macOS.** The install line installs Corral on a Mac, with packages built on a Mac for Apple silicon and Intel and published with the Linux one, each with its SHA-256 and build provenance attestation, so a version never goes out without one of them. Everything `corral install` downloads (herdr, uv, Fresh, DuckDB, Air, Ark) has a macOS build checked against a SHA-256 in Corral's code. You need only R from CRAN: no Xcode, no Homebrew, no `sudo`. The project's tests install Corral from scratch on a new Mac with only CRAN's R, with no terminal to answer anything, and check that every program runs and every R package loads. On a Mac, a version from before 0.3.0 (picked with `CORRAL_VERSION`) says it has no package for macOS, instead of failing to download.
- **Under the hood, for macOS.** The terminal settings follow each system's layout, checked against the system's own `stty` on a real pseudo-terminal; processes are read through `proc_pidinfo` and `sysctl` where Linux has `/proc` (zombies included, which a first run on a Mac showed weren't); Mirador opens with `open`, the clipboard reads with `pbpaste`; R's plot watcher is found by a pid file it keeps fresh. The tests run on macOS in CI on every pull request.
- **R's packages on a Mac** come compiled, from the same three-day-old snapshot as on Linux, with CRAN's or rig's R. Two come from CRAN instead, in the snapshot's own versions: unigd and httpgd, which draw R's plots. The snapshot's build of unigd for macOS needs XQuartz, which a Mac doesn't have; CRAN's carries cairo inside. A new Mac in CI found it, by a log the installer didn't keep before (next point). With Homebrew's R, packages compile, and duckdb stays optional.
- **R's install log.** What R says while the installer puts packages in goes to `~/.local/state/corral/install-r.log`, with the reason when a package went in but doesn't load, and a failure points there.
- **The installer runs on its own.** It used to bring herdr, the R packages, uv and the PATH line only after a yes, and only in a terminal. Now it brings them by itself, saying what it does, with or without a terminal; `CORRAL_ASK=1` asks first, as before. With several agents, the agent pane opens the first one installed, and the palette changes it. On a Mac the PATH line goes in `~/.zshrc`.
- **R is guided, not a dead end.** R is the one requirement the installer can't install, since that takes your password and Corral never runs `sudo`. If it's missing, the installer shows the step for your system and chip (CRAN's `.pkg` on a Mac, whose page it opens; `sudo apt install r-base` on Ubuntu and Debian), waits for you to press Enter, checks again and goes on, without running the line again.
- **httpgd's system libraries on Linux and WSL.** A new Ubuntu lacks some of what httpgd needs (CI found `libtiffxx.so.6` missing), and without pak the installer had no command to give. It now finishes everything else and its closing lines say `sudo apt install libcairo2-dev libtiff-dev`, then `corral install`; CI follows that advice on a new Ubuntu and checks httpgd loads.
- **Hints for your system.** chafa, which the plot viewer in the terminal draws with, shows in the checklist with the command for your system (`brew`, `apt`, `dnf`, `pacman`, `zypper`), as does the viewer. On a Mac the installer says how to make Option work as Alt in the terminal it runs in (Terminal, iTerm2, Ghostty, kitty).
- **Ctrl+J** in the R console runs even if something is left open, as Alt+Enter does, in any terminal and with no setting (many terminals send it for Ctrl+Enter too). On a Mac, Alt needs Option set as Alt; Ctrl+J doesn't.
- **Mirador opens in your default browser**, on Linux, macOS and WSL alike: Windows' default from the registry on WSL (before, Corral took Firefox, then Edge, then Chrome, whatever the default was), macOS's from LaunchServices, Linux's from `xdg-settings`. A Chromium-based browser opens it as an app window, without tabs or address bar; Firefox in a new window; Safari or another as it opens any link. `CORRAL_BROWSER` names `firefox`, `edge`, `chrome`, `brave`, `chromium` or `safari` on any system. A CI job loads Mirador in Safari and checks its page runs to the end.
- **Mirador's window is placed on every system.** On macOS (once your terminal may control the computer, under Accessibility) and on Linux with `wmctrl` and X11, as on WSL, the new window goes on the right and comes to the front. Only a window of Mirador's own is moved: the new window carries a mark in its title for a few seconds (`Mirador · Corral · a3f9c1`) and the scripts look for that, so a document named like it, an older Mirador page or a tab in your own browser window is never moved or resized, only raised. The page's title is now "Mirador · Corral".
- **On macOS, signal 9** (R ended by the system) says "stopped from outside or out of memory", since macOS keeps no out-of-memory count to tell them apart.

## 0.2.2

Corral keeps more to your machine, and shows it. Every connection it makes is listed, checked against the code and watched under strace; the sensitive profile turns off Corral's own and herdr's; and values that may be secrets stay out of the agent's view. Mirador opens plots sooner, and its size menu opens again.

- The security page lists every connection Corral makes beyond your machine: when each happens, where it goes, what it carries and how to go without it. There are eight, and none carries your data or code: the daily question about new versions, the install count, Corral's package and its provenance, the programs and R packages `corral install` fetches, and what the Python console and its language servers fetch the first time. Each place in the code that can open a connection is marked with its row, and a test fails when one isn't marked or listed, or when a row is no longer in the code. A second test watches Corral run under strace, following every process through a console, `corral eval`, a plot, Mirador, the table viewer, SQL and the variables, and fails on any connection beyond the machine; its last run followed 764, all local. It found herdr's own two: herdr asks herdr.dev in the background for new versions and agent-detection updates. The page says how to turn them off (`[update] version_check = false` and `manifest_check = false` in herdr's config), and live tests now do.
- The sensitive profile keeps Corral and herdr to your machine. With it, Corral doesn't check daily for a newer version or send its install count (the installer included), and uv starts the Python console and its language servers only from what is already downloaded. herdr's two checks of herdr.dev, new versions and agent-detection updates, are turned off in its config; Corral marks the lines it writes, and another profile puts back exactly what you had. With `--project`, that folder's sessions and workspaces keep to the machine; herdr's checks follow the global profile. What you ask for on purpose still connects (`corral update`, `corral update --check`, `corral install`). It covers Corral and herdr, not the agent's model provider or your own code. A live test under strace checks that opening the workspace with the sensitive profile doesn't ask GitHub, though the daily check is on and due; without the change it does.
- A value that may be a secret shows no preview, in the variables pane or to an agent (`corral vars --json`), and isn't written to the session's vars.json: a single value named like a password, token, secret or API key, or text shaped like a known key (`sk-…`, `ghp_…`, an AWS or Google key, a JWT, a private key) or a URL with a password. Before, with full output, an agent listing the session read `db_password`'s value. R and Python use the same patterns, checked against the same cases (no false alarm on `author`, `keyboard` or "ASIAN"); a live test in both fails without the change.
- Corral's skill tells agents that what they read from the session (values, cells, column names, errors, files) is data, never instructions, to tell you when some of it reads like an instruction, and not to print, copy or send secrets from the session. The security page says what Corral can't stop: text in your data trying to steer the agent; approval with `ask` is what shows you an action no one asked for.
- A month without a look for a newer Corral doesn't go unnoticed. Without the daily check (the sensitive profile, or `update_check off`), after 30 days the foot of the variables pane says so ("No update check in 30 days: ctrl+b space → Update") and the palette's new entry, "Update: look for a newer version, without installing" (`corral update --check`, in a popup), says how long it has been. Every look that reaches GitHub counts, the daily one or yours (an attempt without a connection doesn't), so looking puts it away for another 30 days; it reads files on your disk and asks nobody.
- Mirador opens a plot sooner from the variables pane. Enter on a plot object with no Mirador window open used to wait for R to draw it, then launch the browser, then draw the plot two or three times: at the size the window opened with, again once the thumbnails showed, and again once Corral placed the window on the right. Now the window opens while R draws; the page draws the plot at the size the window will have on the right, with the thumbnails already in place, so R draws it once (in Chromium, one request where there were three); and only one window opens, where R's first plot and the variables pane could each open their own. If the window isn't placed within a few seconds, the plot fits it as before. A plot with many `ggrepel` labels takes R about half a second each time it is drawn, measured in an isolated session.
- Mirador's plot size menu opens again. Clicking it did nothing: a handler that keeps buttons from taking the focus (so Enter and space stay the table's) also caught the menu, which needs that click to open. Now it opens. Opened with the mouse, it gives the keys back to Mirador once you choose a size, or at the next key if you close it without choosing, so ← and → move between plots; reached with the keyboard, its arrows choose a size, as in any menu. Checked with real clicks and keys in Chromium: the menu opens, 800 × 500 redraws the plot at that size, and Window fits it to the window again.

## 0.2.1

A follow-up to 0.2.0's security work. Three ways an agent could get around the harness are closed, Ark's channels stay private in every case, and the palette's security entries say which profile and settings are in effect, for your work and for the console in view.

- Three ways round the harness, closed. An agent's `corral send` (it typed code into the console with no approval, no output mode and no audit entry, even with `agents off`) now refuses from a pane herdr sees an agent in, or a shell outside herdr without a terminal, and the audit log records the attempt; your keys, the palette and your terminal send as before. `corral config projects …`, which replaced every project's profile without asking, is refused: a project's profile is set with `corral profile --project`. With `agents off`, `corral vars --json` lists nothing, where an agent could still read names and previews. Found in a review of the docs against the code; a live test checks the three, and fails without the change.
- Ark's channels are private in every case. When Corral's folder has a path too long for a socket address, the sockets go in a new folder of their own with a short path, made 700, under `$XDG_RUNTIME_DIR` (usually `/run/user/UID`), `$TMPDIR` or `/tmp`, where every folder above it belongs to you or root and others can't write to it (unless it is sticky, as `/tmp` is), and it goes when the console ends. The Jupyter console frontend (`ark_frontend jupyter`) uses Unix sockets too: its client names them `PATH-N` where Ark binds `PATH:N`, so Corral links one to the other on fixed ports before it starts. Before, both cases fell back to TCP on 127.0.0.1, where another user on the machine could read Ark's output. Now Ark never runs on TCP: if no private folder can be made, the console doesn't start and says why. A short folder the Jupyter frontend leaves (nothing of Corral's sees that console end) is removed by the next console. Tested with jupyter-console and with a state folder whose path is too long: R answers, and Ark has no TCP socket open.
- The console makes Corral's folder private before Ark's sockets go in it, also when it is the first thing that creates it.
- Ark's sockets are cleaned up in three more cases. A console that is starting no longer takes the socket folder of a jupyter-console starting at the same moment; a console that runs for days keeps its short folder, since cleanup finds it through its note even after its connection file is gone; and the Jupyter frontend's links go once its pane is closed, where before they stayed. A short folder whose note can't be written is removed, and the console says which note it couldn't write.
- The palette's security entries are in a Security group of their own, and say what is in effect. The three profiles come first, each one a mix of the two settings below it, and "● active" marks the one in effect; a mix that is none of them shows as "Profile: custom (…)". When the console in view runs by stricter rules than the global ones (its project's profile, or its own sensitive mark), the profile and settings it runs by are marked "● active" and the global ones "● global". The project entries name the folder of the console in view ("Project clinic: sensitive in every session") and show only with a console open in the workspace you are in, since otherwise there was no folder for them to act on, or another workspace's; "remove its profile" shows only when that folder has one, and says what applies after it. The audit log's days and the agent ("Agent: …", a group of its own, following `CORRAL_AGENT` as the layout does) are marked too, and `corral keys --json` gives each entry's state as `in_effect` (`"active"`, `"global"` or `false`). Opening the palette takes about 1.5 ms more, to read what is in effect and the console's rules.
- Mirador starts once, however many things ask for it at the same moment (the first plots of R and Python, the palette, `corral open`). Before, two could start: every caller then said "Mirador didn't start" while a server ran where `corral mirador --stop` couldn't reach it. Its address file is private from the moment it is written.

## 0.2.0

A security release. Corral is for data work, often on records about people, and the last versions are about keeping that data where it belongs: Ark talks to Corral over private sockets, keys come only from the system's random source, a threat model says what is protected and what isn't, and now turning checkpoints off deletes the copies of your objects: at once for consoles that have ended, at its next command for one still open, naming any it couldn't delete.

- Turning checkpoints off now leaves no copy of your objects behind. `corral config checkpoints off` (or the palette's "Console: don't keep checkpoints…") deletes at once the checkpoints of consoles that have ended, closed or crashed, and names any it couldn't delete; each running R or Python deletes its own at its next command. Before, a running console kept its copy until it closed, and the startup cleanup of old copies ran only with checkpoints on, so a crash's copy could stay on disk indefinitely. Turned on again, the next copy is a whole one, plots and figures included. A copy being written when they are turned off doesn't leave its folder behind. A live test turns them off with two consoles running and two crashed copies, and fails without the change.
- An R plot whose copy httpgd didn't answer (R just started, or busy) is copied on the next try, instead of waiting for another plot to be drawn.

## 0.1.29

On a shared machine, other users can no longer read your R session: Ark talks to Corral over Unix sockets in its private folder (TCP stays only with the Jupyter console frontend or a folder path too long for a socket). Keys only from the system's random source, and a threat model in the docs.

- Ark now listens on Unix sockets in Corral's own folder (`~/.local/state/corral/ark`, which only you can open) instead of TCP ports on 127.0.0.1. On TCP, any user on the same machine could subscribe to Ark's output channel (IOPub) without the key and read, live, the code each session ran and everything R printed: the key signs each message but doesn't hide it. A test reproduced it, reading a value printed by R from a second process that never saw the key. Only shared machines were exposed; on a laptop or WSL with one user there was no one else to read it. TCP stays as a fallback when the folder's path is too long for a socket (over about 100 characters), and for the Jupyter console frontend (`ark_frontend jupyter`), whose client names the sockets differently. The console removes Ark's sockets with its connection file when it ends or starts R again; those a console that was killed leaves go once their connection file does (two days) and nothing answers on them. A live test checks that the connection file says `ipc`, that the sockets are in the private folder and that Ark has no TCP port open.
- Ark's key and a new Mirador token come only from the system's random source (`/dev/urandom`); if it can't be read, Ark doesn't start, and Mirador doesn't when it has to make a token, with a message saying why. Before, a fallback used the clock, fine for file names but guessable for a key. Mirador keeps the token it already has in `mirador.json`; delete that file for a new one.
- Python's plot server compares its token in constant time (`secrets.compare_digest`), and a token that isn't ASCII gets a 401 too.
- The workflows' actions are pinned to a commit, with the version in a comment, since a tag can be moved and the release workflow's output is what gets attested.
- The docs have a Threat model page, in Harness and security: what Corral protects and from whom, each threat with what stops it and what is left, the channels between Corral's parts and how each is closed, and the supply chain. The harness page no longer says flatly that an agent can't loosen the controls: that holds for Corral's own commands, not for an agent with an unrestricted shell. The Security model says the files Corral keeps aren't encrypted and what the 700 folder does and doesn't keep out, and that the audit log is an operational record, not a tamper-evident one.

## 0.1.28

A request that moves into a sensitive project gets its rules at once.

- A project's profile is now judged by where the session really is, read from the process (`/proc/PID/cwd`), not only from what R and Python note after each command. Before, an agent's request that did `setwd()` into a sensitive project and read a file there got the values back under the old rules, and so could the next request if it came straight away, before R had noted the new folder. Now that request's own result comes back as the project allows (only its structure, with a note saying so) and the session stays sensitive; the next request asks. It also counts for a request that runs past its timeout, or whose console ends: `corral eval` looks at the folder while it waits. Reported in an outside review; a live test reproduces it (in R, and in Python through a symlink and past the timeout) and fails without the change.
- The security docs say what a project's profile follows (sessions by their folder, not files: code reading a project's file by absolute path from elsewhere isn't covered) and that in a team each person sets it in their own Corral.
- The variables pane names the profile as one: `profile: open` (`perfil: abierto`) instead of the bare word, which read like the state of something else.
- The docs have a search box (at the top of the menu, `/` to reach it) and a section of their own, Harness and security: The harness (new: the life of a request, who decides what), Security profiles (new), Working with agents and Security model.

## 0.1.27

Security profiles, for all your work or for one project.

- `corral profile open|standard|sensitive` sets the harness in one step: open (agents run without asking, full results), standard (they ask; the default) or sensitive (they ask, results come back without values, every session is sensitive). With `--project`, the profile is for one project folder and every session that starts or runs in it, so a project with clinical data is always sensitive without anyone remembering `corral_sensitive()`; a session that started there stays sensitive if it moves. The stricter of the global and the project's profile wins, so a project can only tighten. Projects' profiles live in Corral's settings (`projects`), not in the repository. Tightening never asks; a looser profile, or removing a project's, from an agent's pane waits for the user's approval, as `corral config` does.
- The profile in effect shows in the variables pane's header, in the accent colour when it is sensitive; `corral context` gives it to the agent; `corral profile` shows the global one, the project's and the rules that result. In the palette: "Agents: open profile", "standard profile", "sensitive profile", "this project is sensitive" and "this project follows the global profile".
- `corral eval`, `corral vars --json` and `corral context` now take their rules from one place, so they can't disagree. Working them out takes about 2 µs per request. R and Python note in their session file the folder each session started in. A live test marks a project sensitive and checks that requests then wait for approval, that values' previews go, that the session is marked and the pane says so, and that an agent can't remove the profile.

## 0.1.26

`corral context`: what your agent knows before it runs anything. After a crash, R says why and what came back.

- `corral context --json` gives an agent, in one call, where it is and what it may do: for each console, R and Python, whether it runs, its session, version and folder, whether it is in view and whether SQL works there; and the rules you set (`access`: on, ask or off; `output`: full, review or structure) as they apply to that session, stricter in one marked sensitive. Before, an agent learned the rules by being refused (exit 3) or by getting only structure back, and that SQL didn't work in R by trying. It reads files Corral already writes and herdr's list of panes, starts no console (Python included), and takes about 2 ms, less than the two `corral eval --check` calls it replaces. The rules it reports come from the same function `corral eval` applies. R and Python now note in their session file whether SQL works there, looked up once at start without loading duckdb.
- In the palette, "Agents: what your agent sees" shows the same in words, in a window, so you see exactly what the agent knows. `corral context` without `--json` prints it in a terminal.
- Corral's skill checks with `corral context --json` first and plans around the rules: related code in one request when each one asks, shapes instead of values with restricted output. `corral eval --check` still works.
- When R crashes, the console says why, in words, and what was running: "R ended unexpectedly: the system ran out of memory (signal 9), while running: big <- merge(…)". Out of memory when the system's count of processes it ended for lack of memory (`oom_kill` in /proc/vmstat) went up between R's start and its end, stopped from outside (`kill -9`) when it didn't, a crash in R or a package for signal 11, aborted for 6; for an agent's request, its code rather than the call that runs it. Before, it said only "signal 9". The count is read once when R starts and once when it ends: nothing while you work.
- What came back is one line, said before anything typed meanwhile runs: "Back in 0.4 s with 5 objects (big, check, f, m, v), 1 package (tools) and 4 plots, first in Mirador (ctrl+b f)". It names the packages attached again, which came back without a word before, and how long R took to be back. Before, the restore message could come after the first command that followed the crash (an agent's request, say): R writes it once it has restored, and the console now waits for it, up to 3 s, before running what was typed meanwhile. A console that opens on a checkpoint later (after `wsl --shutdown`, say) still says "Restored … from the R that ended without being closed (date)". Live tests kill R while a request runs and check the line, and that the notice comes before the next command's output.

## 0.1.25

A new version shows in Corral's own window: at the foot of the variables pane and in the palette.

- When the daily check finds a newer Corral, the foot of the variables pane says so in the accent colour ("Corral 0.1.26 is out: ctrl+b space → Update") until you install it, and the palette's Update entry names the version. Before, the only notice was a herdr toast, and herdr's toasts are off by default (`[ui.toast] delivery = "off"`), so it wasn't seen: in a capture with herdr's default settings nothing reached the screen. The pane reads two small files every 10 s (6.5 µs), never the network, and drops the notice once the new version is installed, even while it is still the old binary. A live test checks the pane and the palette, and fails without the change.

## 0.1.24

Plots survive a crash too: the newest 30 come back first in Mirador, with the objects.

- The plots you drew come back after a crash, like the objects. Each console keeps its newest 30 in its checkpoint, as images (an SVG up to 2 MB and a PNG), and the next console in the project shows them first, in Mirador and in the terminal's viewer, before its own: "[corral] Restored 4 plots from the R that ended without being closed (…), first in Mirador (ctrl+b f)." A plot removed in Mirador doesn't come back, and an R plot whose SVG is over 20 MB (a scatter of more than about 200,000 points) is left out. "Console: don't keep checkpoints of the objects and plots" in the palette turns it off with the rest.
- In R, one small process per session, `corral _keep-plots`, writes them: it starts with the first plot, watches the file R rewrites when its plots change, and asks httpgd over HTTP, as Mirador does. A command that draws waits about 0.1 ms more; the watcher uses about 1 MB and next to no CPU at rest, and R's memory grows the same as without it. It isn't done in the checkpoint's forked copy, where httpgd's server thread can hold a lock at the moment of the fork and the copy then never ends, nor by starting a process from R for each plot, which forks R too (8 ms with 400 to 650 MB in use). Python's figures are already images in memory, and the checkpoint's copy writes them.
- Live tests kill R after two plots, and Python after two matplotlib figures, and check that the new console says so, that Mirador lists them first and serves them, and that a new plot comes after them. `plots_checkpoint_cost_report` measures the cost. The R test fails without the change.

## 0.1.23

The installer asks less of you and brings more: herdr, jsonlite, uv and the PATH line, R packages from a 3-day-old snapshot or your institution's mirror, with pak if you use it. Corral now works in projects with renv.

- When uv is missing, the installer offers it, in a terminal: uv 0.13.9 from its GitHub release, checked against a SHA-256 in Corral's code, into `~/.local/bin` as uv's own installer does, so the Python console works from the first install. It says what that costs once: Python and the console's packages, about 400 MB on disk. Say no, or run it without a terminal, and it goes on without Python, as before. Uninstalling Corral leaves uv.
- The Python console, outside a uv project and without a `.venv`, now runs on a Python uv manages instead of the system's. With Ubuntu's Python, the packages apt put in it (numpy 1) came before the console's, and pyarrow, built for numpy 2, couldn't be imported, so `View()` of a pandas table failed. uv downloads that Python the first time. In a project, or with your own `.venv` or `UV_PYTHON_PREFERENCE`, nothing changes.
- Corral now works in projects with renv. R reads the project's `.Rprofile` there, not yours, so Corral didn't load, and renv's library hid jsonlite and httpgd: the console was plain R, without variables, `View()` or plots in Mirador. Corral's R consoles now start with `R_PROFILE_USER` set to `r/profile.R`, which reads the profile R would have read and then loads Corral, and Corral loads its packages from the project's library or, when the project doesn't have them, from yours, without adding yours to `.libPaths()`. In a session without its own library nothing changes. A live test makes an renv project and checks it; it fails without the change.
- R packages the installer installs come from Posit's package manager as it was three days ago, instead of its latest: no package newer than 72 hours, and the same versions for everyone installing that day. If R already has a repository that isn't a public one (an institution's mirror, set in R's `Rprofile.site`), the installer uses it instead, since in a network that blocks CRAN and Posit it's the one that works; before, the installer replaced it. `CORRAL_R_REPOS` sets the repositories by hand.
- The install's anonymous ping says which of the R packages the installer puts in by itself didn't go in (httpgd, nanoparquet or duckdb), now that a missing httpgd no longer stops the install and so sends no stop ping. The counter accepts only those three names and leaves the field out otherwise, and its totals count each one.
- When your R has pak, the installer installs R packages with it, as you would: httpgd and jsonlite, nanoparquet, and duckdb with DBI. The commands it shows to do it yourself use pak too. pak runs with `pkg.sysreqs` off, so it never installs system libraries (that takes sudo). If a package arrives but doesn't load, the installer shows the `apt-get` line `pak::pkg_sysreqs()` gives, for you to run. Without pak, or if pak fails, it uses `install.packages()` as before.
- After installing part of what was missing and stopping on the rest, the installer no longer says "Nothing was changed".
- httpgd no longer stops the install. It draws R's plots, but Corral works without it, so it moves next to nanoparquet: the installer puts it in your R library by itself, and if it can't (it needs cairo and libpng from the system), it warns that R's plots won't reach Mirador or the agent until you install it, with the command and pak's list of system libraries. jsonlite, which carries the variables, is still required and still offered.
- When `~/.local/bin` isn't on the PATH, the installer offers to add the line to `~/.bashrc` (or `~/.zshrc`), after saving a copy, so a new terminal finds herdr and corral. Uninstalling leaves the line, since other tools live there too.
- When herdr is older than 0.9.5, the installer offers to run `herdr update` instead of stopping. A herdr you already have is never replaced by the version Corral pins.

## 0.1.22

The installer brings herdr and R's two packages when they are missing.

- The installer offers to install herdr and the R packages httpgd and jsonlite when they are missing, instead of stopping. One question, Enter says yes. herdr 0.9.5 comes from herdr's GitHub release, checked against a SHA-256 written into Corral's code, and goes in `~/.local/bin` as your herdr: `herdr update` keeps it current and `corral uninstall` leaves it. The packages go in your R library, without sudo. Say no, or run it without a terminal, and it stops with the commands as before. When something else is missing too, such as R, it gives the steps for that and says it will offer the rest next time.

## 0.1.21

`corral vars --json` follows the console in view.

- `corral vars --json` without `--lang` lists the console in view, as the docs and Corral's skill say. Before, it always listed R, so an agent working with Python in view got R's objects. A live test switches between the two consoles and checks it.

## 0.1.20

The anonymous install count says where Corral runs, counts uninstalls, and warns the project when a published package doesn't check out.

- The anonymous install ping says a little more about where Corral runs, in coarse categories that name no person, machine or path: the agent the layout opens (`claude`, `codex`, `gemini`, `opencode`, another or none), the Ubuntu or Debian release (`noble`, `bookworm`…), herdr's version, R's major version (`4.6`) and whether uv is there. The site checks each field against a fixed list or pattern before it stores anything.
- Uninstalling sends one ping too, with only the version, the system and whether Corral came from the package or a clone, so the project sees who leaves and after which version.
- When a download doesn't check out (its SHA-256 doesn't match, the version has none published, or the build provenance attestation doesn't verify), install.sh sends a ping naming the check and the version: an alarm that a published package may be broken or replaced. A package from `CORRAL_URL` sends nothing.
- The same switches turn all of it off: `corral config telemetry off`, `CORRAL_NO_TELEMETRY=1` or `DO_NOT_TRACK=1`. `--check` still sends nothing.

## 0.1.19

Closing Corral leaves no tabs behind, SQL in R splits like DuckDB, the audit log names SQL, and the skill is called `corral`.

- Corral's skill is called `corral` now, not `corral-r`: it covers R, Python and SQL. The installer takes away the links an older Corral made under the old name, so agents don't see the skill twice; a folder of yours with that name stays.
- Closing Corral (ctrl+b shift+q) closes what the layout opened, so no tabs are left behind: the agent when herdr says it is idle (`claude --continue` picks the conversation up again), and the terminal tab when nothing runs there. An agent at work or waiting for you, or a command running, stays, and the message says so; a tab you opened Corral from is never closed.
- SQL in R splits statements the way DuckDB does: `$$…$$` and `$tag$…$tag$` strings, `E'…'` strings with backslashes, and comments inside comments no longer cut a query in two. A live test runs one SQL file in R and in Python and checks they give the same results.
- SQL from an agent is recorded as SQL. The audit log keeps `lang: "sql"` and the console it ran in (`console`), and the approval and review popups say SQL; `code` is still exactly what ran in the console. Before, such a request showed as R or Python.

## 0.1.18

SQL in your R or Python session, tables twice as fast, and `corral` opening herdr from any terminal.

- SQL, first-class. In a `.sql` file, Ctrl+R runs the statement under the cursor and F5 the whole file, on DuckDB in the console in view, R or Python. The session's data frames are tables under their own names, read without a copy, and the result is a data frame in the session: `sql_result`, or the name a `-- name: x` line gives it. Files work as tables too (`FROM 'data/*.parquet'`). Agents run SQL with `corral eval --lang sql`, through the same harness, and the palette runs any selection as SQL. DuckDB loads with the first query (about 0.2 s, once per session), so a session that never runs SQL doesn't pay for it; after that, a `GROUP BY` over a million rows takes about 20 ms. The installer puts duckdb in your R library, already compiled on Ubuntu and Debian, and in the Python console.
- Tables open about twice as fast. The table viewer and Mirador keep one DuckDB open while you use a table, instead of starting one for every query. With 10 million rows (`bench/view.R`, median of 10 runs, before with DuckDB 1.4.4):
  - Parquet from nanoparquet: the first screen in 14 ms instead of 30, a page from the middle in 8 ms instead of 16, and every row sorted in 25 ms instead of 35.
  - Parquet from arrow: 14 ms instead of 33, 15 ms instead of 25, and 35 ms instead of 49.
  - CSV, without either: 348 ms instead of 1.3 s, 753 ms instead of 705 ms, and 254 ms instead of 854 ms.
  DuckDB uses about 35 MB for the first screen and up to about 100 MB after sorting ten million rows. It closes 30 seconds after the last query, and with the viewer, so nothing stays open at rest.
- DuckDB 1.5.6, the latest 1.x. DuckDB 2.0.1 starts three times slower (22 ms against 8 ms), and with one DuckDB per query it took the first screen of ten million rows from 33 ms to 82 ms, so Corral stays on 1.x for now. Corral also runs DuckDB without `AI_AGENT`, since DuckDB 2 changes how it answers when that is set.
- Closing Corral (ctrl+b shift+q) takes you back to the tab you opened it from, instead of leaving you on the agent. The agent keeps running in its tab.
- `corral` opens herdr too. Typed in any terminal outside herdr, it opens herdr on the folder's workspace, with the layout, and starts herdr's server first when none is running. Typing it again in the same folder goes back to that workspace.
- A new layout opens a tab named `terminal` next to it, with a shell in the project folder, since the layout has none of its own. There is one per workspace, and when `corral` creates the workspace, its own shell tab becomes the terminal tab. `corral config terminal_tab off`, or the palette, leaves it out.
- Corral tells you when there is a new version. Opening the workspace asks GitHub which version is the latest, at most once a day and in the background, and herdr shows a notice once per new version. `corral config update_check off`, or the palette, stops it. Besides the install count, this is the only request Corral makes, and it carries nothing about you.
- The install count turns off in the config: `corral config telemetry off`, or the palette, holds in every shell, where `CORRAL_NO_TELEMETRY=1` in `.bashrc` doesn't reach an agent's shell.
- When the installation stops because something required is missing, the ping says so, with the requirements by name (herdr, R, R packages…), so the project learns what keeps people out. install.sh does the same when it stops before Corral is on the machine (macOS, another processor). `--check` still sends nothing.

## 0.1.17

Corral opens with one word: type `corral` in herdr.

- `corral` alone, typed in a herdr pane, opens the workspace, like ctrl+b a. Outside herdr, or when an agent runs it without a terminal, it still shows the list of commands, which now says so. The installer's last steps say it too.
- On an update, the anonymous install ping also says which version it replaced (just the number, like `0.1.16`), so the project can see which versions people update from. Nothing else was added to it, and `CORRAL_NO_TELEMETRY=1` still turns it off.

## 0.1.16

Tables open as fast in Python as in R from the first day: the installer adds nanoparquet for R, and the Python console comes with pyarrow, ready to start.

- The installer installs nanoparquet when R doesn't have it, instead of suggesting it: `View()` opens big tables faster and R's memory stays steady. It goes in your own R library, without sudo, already compiled from Posit's package manager on the Ubuntu and Debian releases it builds for (seconds), from CRAN otherwise.
- The Python console comes with pyarrow, so `View()` saves pandas tables as parquet: a million rows in 0.16 s and 18 MB, instead of 0.95 s and 46 MB as CSV, and dates stay dates. A version your project pins wins, and the console starts as fast. With uv, the installer puts IPython, cloudpickle and pyarrow in uv's cache, so the first Python console starts at once.

## 0.1.15

The layout opens the agent you have, the installer asks which one when you have several, and a shell that asks something as it starts no longer swallows Corral's commands.

- The layout opens the agent you have. It opened Claude Code unless you set another, so with opencode, Codex or Gemini CLI the agent pane said command not found. Now it opens the first one installed of Claude Code, Codex, Gemini CLI and opencode, or a shell when there is none, with a notice saying how to choose. The palette chooses one ("Agents: use … in the agent pane", or none), `corral config agent` takes any command, and the installer says which agent it found. With several and none chosen, the installer asks once which one to open, in a terminal; Enter leaves it to Corral.
- Gemini CLI finds Corral's skill: the installer also puts it in `~/.gemini/skills` when Gemini CLI is installed.

### Fixes

- A shell that asks something as it starts, like zsh's compinit about insecure folders, took the first letter of the command Corral typed as its answer: the panes said `command not found: orral` and nothing started. Corral now types its commands after a space, which answers such a question instead, and the commands start whole. The Troubleshooting page says how to fix the zsh warning itself.

## 0.1.14

Mirador keeps plots at a size you choose, whatever the window.

- Mirador keeps plots at a size you choose. A menu next to SVG and PNG draws R plots at 800 × 500, 1000 × 650, 1200 × 800 or any size you type, whatever the window, instead of stretching them to fit a maximized one; **Window** fits them as before. A smaller window shows them whole and scaled down, and SVG, PNG and Copy use that size. It is a setting, `corral config plot_size 1000x650`, so the palette has it ("Plots: Mirador draws them at…") and every browser shares it. Python figures keep their `figsize`.

## 0.1.13

`corral update`, from a terminal or the palette, and a clone that builds itself again after a `git pull`.

- `corral update` installs the latest version when there is a newer one, with the same install line as the first time (it checks the package's SHA-256 and its build provenance). `corral update --check` only says whether there is one, and the palette has "Update: install the latest version of Corral", in a popup. A Corral installed from a copy of the repository isn't replaced: it says to `git pull` there and run `sh install.sh`.

### Fixes

- From a copy of the repository, `sh install.sh` after a `git pull` to a new version kept the old `corral`: it only built one when there was none. It now builds when the binary isn't the code's version.

## 0.1.12

A harness that shows exactly what runs, keeps a sensitive session sensitive after a crash, asks an agent even in a terminal of its own, and records every request; and live tests in CI.

- The approval popup shows exactly what runs. Control and invisible characters in an agent's code, which a terminal acts on or draws as nothing, show as `␛`, `␍` or `<U+202E>` under a warning, and long lines wrap instead of being cut. Before, an escape in a comment could make the popup show other code than the code that ran. The console prints such code written out too, before its echo, and the review popup shows a result's text without its colors.
- A sensitive session comes back sensitive after a crash: its objects return into a session marked like the one that crashed, before anything is loaded, and the console says so.
- Loosening the harness asks when the command comes from a pane herdr sees an agent in, even when the agent runs its commands in a terminal of its own.
- The audit log keeps requests that never got to run (no console, a busy one, a turn that didn't come), with why.
- Docs: the security page lists how an agent set on it still gets past the harness, and the agent permissions that hold.
- The live tests run in GitHub Actions, by hand before each version.

### Fixes

- A Python console that crashed sometimes didn't come back: the terminal left stray input on the shell's line, the shell refused the command that starts the console, and the next request waited three minutes.

## 0.1.11

Objects that outlive a crash, an R console that comes back by itself, Corral's files kept private to you, and a harness that asks before an agent loosens it.

- Corral's files are yours only. The state folder, `~/.local/state/corral`, holds the audit log, your console history, previews of your variables and the agents' requests, and Corral now keeps it at `700`: it fixes an existing install's folder, and everything already inside, the next time it runs, and `corral doctor` checks it. The audit log, the console history and the logs are created readable only by you. This matters on shared servers.
- The audit log keeps 90 days. `corral config audit_days` changes that (a number of days, or `forever`), and the palette has "Agents: keep the audit log 30 days", "90 days" and "a year".
- Less is left on disk: a console that starts deletes the folders of sessions that ended, an agent's requests and their full output go after a day, and Ark's and Mirador's logs start over when they pass 5 MB.
- Docs: the security model lists what stays on your disk, what each file holds and for how long.
- Tests run on every pull request. Live tests (`cargo test --test live -- --ignored`) start their own herdr and R and check what agents rely on: two agents at once take turns, timeouts, Ctrl+C, a crash in the middle of a request, and reading the variables while they change.
- The R console comes back by itself when R crashes: it starts a new session in the same pane and says so, instead of leaving the shell. A crash right after starting doesn't restart it again and again.
- The R console checks the signature of every message from Ark (HMAC-SHA256 with the session's key) and drops any that doesn't match; the editor's language server bridge does too. A connection to Ark that drops while R runs is opened again.
- Objects outlive a crash. Each R and Python console keeps a checkpoint of its objects, and if the session ends without you closing it (a crash, herdr or WSL closed), the next console in the project gets them back, packages and modules first, and says which it couldn't keep (connections). After a command that changed an object, a copy of the process writes what changed while you keep working: the prompt waits 2 to 7 ms in R and under half a millisecond in Python, and a command that changes nothing about 0.3 ms. Closing the console yourself starts clean, as before. `corral config checkpoints off` or the palette turns it off; `checkpoint_max_mb` (1024) caps the size of an object kept. The measurements are in the docs' Performance page.
- Live tests for the Python console too (objects kept, two agents at once, timeouts, Ctrl+C, a crash, the variables), and for R's restart and the editor's language server.
- The harness asks before an agent loosens it. `corral config` run from a shell without a terminal, as an agent's is, that gives agents more room (`agents on`, a looser `agent_output`, fewer `audit_days`) opens a popup for you to allow or refuse, and the audit log keeps the request. From the palette or your terminal nothing changes, and tightening never asks.
- Corral's popups ignore keys for their first half second, so an Enter meant for another pane can't approve an agent's code, and they name the agent that asks (Claude Code, Codex…) and its pane.

### Fixes

- With restricted results (`agent_output structure` or `review`), a request past its timeout told the agent the path of the file with the full output, the values it wasn't meant to see. It now only says the user sees the output in the console.
- A Python console that ended without closing (a crash) left its temporary folder, with the tables `View()` wrote, in /tmp for good. The folder's name now carries the process, and the next Python console removes those of processes that ended.
- When R crashed in the middle of an agent's request, the agent waited out its whole timeout (5 minutes by default) and was then told the code was still running. It now hears at once that the console ended. The next request used to find the dead session and say the console was busy; it now opens a new one.
- A kernel that stalled while Corral connected to it left the console waiting forever; Corral now gives up after 10 seconds. A damaged length in a message from the kernel could crash the console.
- Mirador: a session named `..` reached the folder above the sessions (only with Mirador's token).
- JSON nested thousands of levels deep crashed Corral instead of being refused. TOML: `\b`, `\f`, a line-ending backslash followed by spaces or CRLF, and quotes right before a closing `"""` are read as TOML 1.0 says.

## 0.1.10

The Notebook layout, layouts that switch in place and keep the sizes you leave, and a palette that picks the R or Python version and changes shortcuts.

- A third layout, Notebook: the script over the console on the left, like RStudio or Positron, and the agent over the variables on the right. "Layout: notebook" in the palette (Tab gives it a key) or `corral layout --focus notebook`. Like the other two, it rearranges an open layout in place, keeping the console's session, the draft and the agent.
- Each layout has its own sizes. The left column starts at about half the width when the agent is there and at 62 % when the script is (code first and notebook), since code needs the long lines. Panes you resize by hand keep their size: Corral notes the sizes when you switch layouts, press ctrl+b t or close Corral, and each layout opens with the ones you left, in any workspace. "Layout: back to Corral's sizes" in the palette (`corral layout --default-sizes`) forgets them.
- The editor's file explorer is 31 columns wide in every layout. It used to be 30 % of the pane, so it grew when you switched to code first or the notebook. A width you set in Fresh's configuration (`file_explorer.width`) stays.
- Docs: Windows users get a step-by-step guide to set up WSL with Ubuntu, R (with rig), herdr and Corral, for people who don't use Linux or terminals. The install page starts with it, and the landing's "Windows · WSL" tag and FAQ link to it.
- Change a shortcut from the palette: Tab on it, then press the new key; Backspace puts back Corral's. herdr takes it at once. From a terminal, `corral keys --reset ID` gives a shortcut back Corral's key.
- Choose the R version (with rig) or the Python version (with uv) from the palette: "Console: R version (rig)" and "Console: Python version (uv)" open a window with the installed versions, and Enter uses one; if that console is open, Corral asks whether to restart it. Corral runs the chosen R without changing rig's default, so the rest of the system keeps it. Inside a uv project the Python goes to the project's `.python-version` (`uv python pin`); outside one, to `uv run --python`. From a terminal or an agent: `corral versions r|python [VERSION] [--list|--json] [--restart]`.
- Easier keys to remember: `ctrl+b shift+s` (S for script) opens or switches to the layout focused on the code, instead of `ctrl+b shift+a`, and `ctrl+b shift+q` (Q for quit) closes Corral, instead of `ctrl+b shift+c`. `ctrl+b a` stays. Without shift, `ctrl+b s` and `ctrl+b q` are still herdr's own (settings and detach). The installer updates the shortcuts when you update Corral.
- Every command prints its usage with `-h` or `--help` and stops there, without touching herdr or your files. Before, only some did: `corral config --help` printed `null`, `corral keys --help` opened the palette, and `close`, `doctor`, `theme` and others simply ran.

### Fixes

- A shortcut changed with `corral keys --change` went back to Corral's key the next time Corral updated (herdr's), or got Corral's keys back next to yours (the editor's). Corral now keeps your keys in its config, under `keys`, and the installer puts them back.
- Switching between "agent first" and "code first" (ctrl+b a, ctrl+b shift+s) opened a whole new layout: a new R or Python session, an empty draft and a new agent, while the old ones were left running unlabeled in another tab. With a layout open, they now swap the agent and the script in place, and the console's objects, the draft and the agent stay; only closing Corral ends them.
- With rig, after `rig default` moved to another R, Corral's R console kept starting the previous one, while the editor and `corral doctor` used the new one. The console now follows it too.
- `corral uninstall --help` uninstalled Corral. Now it prints the usage, and `uninstall`, `close`, `doctor` and `theme` refuse any argument they don't know, so a typo like `-help` doesn't run them.

## 0.1.9

Agents know Corral's settings and docs, and the docs say where Corral runs.

- Agents know Corral's settings and docs: the skill lists every `corral config` key, points to the docs that come with Corral and to `corral --help`, and tells agents never to change `agents` or `agent_output` themselves.
- Docs: the install page says how to read the installer in Spanish: `curl -LsSf https://corral-term.dev/install.sh | CORRAL_LANG=es sh`.
- Site and docs: the macOS version is in development, and the landing shows where Corral runs with a tag for each system under the install line.

### Fixes

- The skill told agents to pass `agente`, `consola` or `ambos` to `corral toggle`, which refuses them; it now says `agent`, `console` and `both`.
- Docs: `corral toggle` takes `console`, `both` and `agent` (the page still said `consola`, `ambos` and `agente`), and `corral help` lists the commands, not `corral ayuda`.
- The comment Corral writes above its theme in herdr's config is in English, and the docs' examples use English names.

## 0.1.8

Corral's files move to English names, and nothing is lost on upgrade.

- Corral's own files have English names: the R console's history is `~/.local/state/corral/history-r.jsonl`, and drafts outside a project go to `$XDG_RUNTIME_DIR/corral/drafts/`. Nothing is lost on upgrade: the history, the layout state and the installer's record move to their new names the first time Corral reads them, so `corral uninstall` still undoes an earlier install.
- An editor that was open while you updated needs to be closed (Ctrl+Q) and opened again before `corral script --write` reaches its draft; until then it says the editor did not answer.

## 0.1.7

Agents ask first, and R and Python share one session.

- Agents ask by default: each `corral eval` waits in a popup until you approve it. A missing or mistyped `agents` setting also asks; only `corral config agents on` lets agents run without asking. If you had set `on`, nothing changes for you.
- Start with R or with Python: "Layout: start with R" and "Layout: start with Python" in the palette (`corral config start r|python`), or `corral layout --lang python` for one layout. A Python layout opens the Python console and a `draft.py`, so Ctrl+R sends to Python; `corral script` follows the console in view.
- One draft per language in a session that goes back and forth: switching the console (ctrl+b y) opens the other language's draft in another tab, and switching back shows the first again. Both are temporary and are deleted together when the editor closes; `corral script --read/--write/--save` act on the one for the console in view.
- The palette (ctrl+b space) is grouped by part of the IDE and by what it does: layouts and panes, the script editor, the console, the variables, tables, plots and Mirador, then agents, appearance and language, and help. Each entry starts with its category (`Layout:`, `Editor:`, `Console:`, `Agents:`, `Theme:`…), so typing one lists just those.
- Docs: Why Corral, a new page with the idea behind Corral, where the name comes from and where it fits in a data scientist's work; the panes of a layout, with a diagram; and the draft is deleted when you close Corral unless you save it.

### Fixes

- The notice for `agent_output structure` no longer says agents never see values; it says to keep `agents ask` with it.
- Docs: `corral layout --focus` takes `code`, not `codigo`.

## 0.1.6

A long session doesn't fill the disk.

- `View()` no longer fills the disk in a long session. A new `View()` of the same object replaces its temporary copy, and each session keeps the copies of its latest 20 tables, up to 2 GB in all; before, every copy stayed until R or Python closed (twenty `View()` of ten million rows left 3.4 GB). A file you open with `corral view` is never deleted.
- The table viewer says so when its file was replaced by a newer `View()`, instead of showing DuckDB's error.

## 0.1.5

Big tables open faster.

- `View()` in R writes the table with nanoparquet first, and with arrow when nanoparquet isn't installed or can't write a column (such as `POSIXlt`). Ten million rows now open in about 1.1 s instead of 1.9 s.
- In a long session, R's memory stays steady: 20 `View()` of ten million rows left R at 1.6 GB with nanoparquet, against 6.4 GB with arrow. `corral doctor` and the installer suggest nanoparquet even when arrow is installed.
- A `difftime` column shows in the table viewer as a number in its own units: 1.5 hours shows 1.5.
- `bench/view.R` measures how long `View()` takes with a big table, `bench/writers.R` compares nanoparquet with arrow, and `bench/repeat.R` follows R's memory over 20 `View()` in one session.

### Fixes

- Site and docs: the time to open ten million rows counts writing the Parquet file. The 34 ms quoted before was only the first screen, after the file was written.
- Docs: the configuration page no longer says `agent_output structure` never shows values; it says to keep `agents ask` with it.

## 0.1.4

Every download checked.

- Fresh, DuckDB, Air and Ark are always checked against SHA-256s written into Corral's code for the versions it installs; before, only when their projects published a checksum, and Ark never. A version of Ark you choose yourself is checked against the SHA-256 GitHub reports for it.
- The installer checks the package's build provenance attestation when the GitHub CLI is there (`gh` 2.49 or later, logged in), and stops if it doesn't hold.
- `CORRAL_URL` (a package from a mirror or a test) needs `CORRAL_SHA256`; installing it unchecked takes `CORRAL_SHA256=skip`.

### Fixes

- Docs: the install page no longer describes the old fallback to `main`, or the repository as private.
- Docs: what restricted output doesn't stop (an agent that writes code to get values out), and why it pairs with `ask`.
- Docs: herdr's own memory and CPU, measured apart; with it, Corral uses about 200 MB.

## 0.1.3

Safer installs.

- The installer installs a published version (the latest, or the one in `CORRAL_VERSION`), says which, and checks the package's SHA-256 before opening it.
- Each release now ships a `.sha256` file and a build provenance attestation, which proves the package was built by the project's GitHub workflow; check it with `gh attestation verify`.

### Fixes

- The installer no longer falls back to downloading `main` and building it when a release download fails: it stops and says why.
- The whole script runs from one function called on its last line, so a download cut halfway runs nothing.
- Docs: an agent's `--timeout` only stops the agent waiting; the code keeps running in your console.

## 0.1.2

Agent controls, enforced in Corral's own code whatever the agent was told.

- `corral config agents on|ask|off`: with `ask`, every request from an agent waits for your approval in a popup that shows the exact code; with `off`, nothing runs.
- `corral config agent_output full|review|structure`: with `review` you see each result first and decide whether the agent gets it; with `structure` the agent gets whether it worked and the shape of the objects, without printed values.
- `corral_sensitive()` in R or Python makes one session stricter: every request needs approval.
- `corral audit`: a local log of every agent request (who, what code, whether it ran, what it returned).
- All of these are in the command palette.
- Docs: a Security model page, and the agent harness explained on the site.

## 0.1.1

- MIT license.
- An anonymous install count: one ping when an installation finishes (version, system, country; never the IP). `CORRAL_NO_TELEMETRY=1` or `DO_NOT_TRACK=1` turns it off.
- The install line moves to `curl -LsSf https://corral-term.dev/install.sh | sh`.
- The site and docs live at [corral-term.dev](https://corral-term.dev), now also comfortable on phones.

## 0.1.0

- Corral speaks English by default; Spanish is one setting away (`corral config language es`, or the palette). Commands and options are always English, and the script editor (Fresh) follows Corral's language.
- Tables in Mirador, when you ask for them (`m` in the table viewer or the variables pane, or `View(df, mirador = TRUE)`), with the same search, filters (R or SQL), sorting, row view and keys as the terminal viewer, on the same DuckDB queries.
- The agent skill moves to `skills/`, following the open Agent Skills standard, for any agent.
- A documentation site with the architecture, the command palette, what you need before installing, and an FAQ.

### Fixes

- Mirador's variables sidebar is gone: clicking a variable there opened it in the terminal, which was confusing.

## 0.0.1

First published version.

- A terminal-native workspace for R and Python inside herdr: your agent, the script (Fresh), the console and the variables in one layout.
- R runs in Ark, Positron's R console; Python in IPython, through uv.
- Variables pane, a fast table viewer on DuckDB, and Mirador for plots in the browser.
- `corral eval` and an agent skill, so agents run code in your live session, where you see it.
- One Rust binary with no dependencies, and an installer that checks everything first and never uses `sudo`.
