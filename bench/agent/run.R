# How an agent does an analysis in a Corral session, measured from what Corral recorded
# and what the session holds, never from what the agent says it did.
#
#   Rscript bench/agent/run.R [--times N] [--model M] [--no-hint] [--budget USD] [--timeout S] [task ...]
#                                                         (every task, once, by default)
#
# Each task (bench/agent/tasks.R) is a question about the synthetic data of
# bench/review/data.R, asked of Claude Code (claude -p) running in the agent's pane of a
# Corral session of its own: a herdr server, a workspace and Corral's layout with an R or
# Python console, in a folder under /tmp (herdr's socket path must stay short). The agent
# gets your Claude Code sign-in and nothing else of your config: Corral's skill from this
# repository and its start hook (corral context --agent-start), without your settings,
# CLAUDE.md, memory, plugins or MCP servers. Agents run without asking ("agents": "on"),
# as for synthetic data; with the sensitive profile each request waits for an approval,
# which the benchmark gives, as a user who approves everything would, and counts.
#
# For each run it records:
#   correct    the object the task names, read from the session as you, equals the
#              answer computed from the data (relative tolerance 1e-3); for a task that
#              asks for a script, the file it writes holds the right result
#   corral     the agent's runs through corral eval (its lines in the audit log)
#   outside    shell commands of the agent's that ran R, Python or DuckDB outside Corral
#   peeked     times the agent opened a data file itself: cat, head and the like on
#              data/, or its Read or Grep tool there; with the sensitive profile, values
#              that reached the model without Corral
#              (both find the common forms, through env, timeout, a full path or sh -c;
#              a command built from a variable, or a file read by a script of the
#              agent's own, isn't counted)
#   verified   for a task that asks for a script: corral verify gave it a verified receipt
#   approvals  requests that waited for an approval
#   cost, turns and seconds, from Claude Code's result
# It prints each run and the totals, and keeps each transcript, audit log and the agent's
# last message in a folder it names at the end.
#
# It spends your account's tokens: with Opus 5.5, about USD 0.3 a task, capped by
# --budget (USD 1 a task by default). CORRAL names the corral to run (corral on the PATH
# by default), with its R integration and the plugin's popups: compare two builds of
# Corral on the same tasks. The skill is this checkout's: to compare two skills, run the
# benchmark from each checkout. --no-hint runs with `corral config agent_hint off`: the
# agent hears nothing at its start, and has only its skill. Where Claude Code's sign-in
# isn't a file (macOS keeps it in the Keychain), set ANTHROPIC_API_KEY.

args <- commandArgs(trailingOnly = TRUE)
opt <- function(name, default) {
  i <- which(args == name)
  if (!length(i)) return(default)
  value <- args[i + 1L]
  args <<- args[-c(i, i + 1L)]
  value
}
times <- as.integer(opt("--times", "1"))
model <- opt("--model", NULL)
budget <- opt("--budget", "1")
limit <- as.numeric(opt("--timeout", "600"))
no_hint <- "--no-hint" %in% args
args <- setdiff(args, "--no-hint")
if (!requireNamespace("jsonlite", quietly = TRUE)) stop("the benchmark reads the agent's transcript with jsonlite: install.packages(\"jsonlite\")")

here <- dirname(normalizePath(sub("^--file=", "", grep("^--file=", commandArgs(FALSE), value = TRUE)[1L])))
repo <- normalizePath(file.path(here, "..", ".."))
source(file.path(repo, "bench", "review", "data.R"))
source(file.path(here, "tasks.R"))
cases <- if (length(args)) args else names(tasks)
unknown <- setdiff(cases, names(tasks))
if (length(unknown)) stop("no such task: ", paste(unknown, collapse = ", "))

corral <- Sys.getenv("CORRAL", unname(Sys.which("corral")))
if (!nzchar(corral)) stop("no corral on the PATH: set CORRAL to the one to measure")
corral <- normalizePath(corral)
# This repository's own build reads this tree's files (r/corral.R, the plugin); another
# version keeps its own.
own_build <- startsWith(corral, file.path(repo, "rs", "target"))
if (!nzchar(Sys.which("claude"))) stop("the benchmark runs Claude Code: claude isn't on the PATH")
if (!nzchar(Sys.which("herdr"))) stop("the benchmark opens a Corral session: herdr isn't on the PATH")
claude_home <- Sys.getenv("CLAUDE_CONFIG_DIR", file.path(Sys.getenv("HOME"), ".claude"))
credentials <- file.path(claude_home, ".credentials.json")
if (!file.exists(credentials) && !nzchar(Sys.getenv("ANTHROPIC_API_KEY"))) {
  stop("no Claude Code sign-in in ", credentials, ": sign in with claude, or set ANTHROPIC_API_KEY")
}
# Run from a herdr pane or not, the sessions here are the benchmark's own.
Sys.unsetenv(c("HERDR_ENV", "HERDR_PANE_ID", "HERDR_WORKSPACE_ID", "HERDR_PLUGIN_ID", "HERDR_PLUGIN_CONTEXT_JSON",
               "TMUX", "ENV", "WSL_DISTRO_NAME", "CORRAL_REPO", "R_PROFILE_USER"))
base_path <- Sys.getenv("PATH")

out <- file.path(dirname(tempdir()), format(Sys.time(), "agent-bench-%Y%m%d-%H%M%S"))
dir.create(out)

read_jsonl <- function(path) {
  if (!file.exists(path)) return(list())
  lines <- readLines(path, warn = FALSE)
  Filter(Negate(is.null), lapply(lines[nzchar(lines)], function(l) tryCatch(jsonlite::fromJSON(l, simplifyVector = FALSE), error = function(e) NULL)))
}

# The shell commands of the agent's that ran analysis outside Corral, and those that
# opened a data file: each command split at ; && || | and new lines outside quotes, with
# the bodies of its here-documents (the code it sends to corral eval) left out, what
# `sh -c` runs looked into, and a part that runs corral not counted.
shell_parts <- function(command) {
  command <- gsub("(?s)<<-?\\s*['\"]?(\\w+)['\"]?[^\n]*\n.*?\n\\s*\\1\\s*(\n|$)", "\n", command, perl = TRUE)
  # Split outside quotes only: a ; inside the code given to corral eval isn't a command.
  tokens <- regmatches(command, gregexpr("'[^']*'|\"(\\\\.|[^\"\\\\])*\"|[^;|&\n'\"]+|[;|&\n]+|['\"]", command, perl = TRUE))[[1]]
  parts <- character()
  current <- ""
  for (t in tokens) {
    if (grepl("^[;|&\n]+$", t)) {
      parts <- c(parts, current)
      current <- ""
    } else current <- paste0(current, t)
  }
  parts <- vapply(trimws(c(parts, current)), bare, "", USE.NAMES = FALSE)
  # What a shell given a command line runs: its own parts.
  parts <- unlist(lapply(parts, function(p) {
    inner <- regmatches(p, regexec("(?s)^(?:ba|z|da)?sh\\s+-c\\s+(['\"])(.*)\\1\\s*$", p, perl = TRUE))[[1]]
    if (length(inner) == 3L) shell_parts(inner[3]) else p
  }))
  parts[nzchar(parts) & !grepl("^corral\\b", parts, perl = TRUE)]
}
# A command as it runs: without the variables set before it, the wrappers that run it
# (env, timeout 5, nice, nohup, command, exec, time) and the folder of its program
# (/usr/bin/python3, .venv/bin/python).
bare <- function(part) {
  repeat {
    before <- part
    part <- sub("^\\w+=\\S*\\s+", "", part, perl = TRUE)
    part <- sub("^(env(\\s+-\\S+)*|timeout(\\s+-\\S+)*\\s+\\S+|nice(\\s+-n\\s*\\S+|\\s+-\\S+)?|nohup|command|exec|time)\\s+", "", part, perl = TRUE)
    if (identical(part, before)) break
  }
  sub("^\\S*/(?=\\S)", "", part, perl = TRUE)
}
# Common forms, not every way there is: a command the agent builds from a variable, or a
# file it reads from a script of its own, isn't counted.
runs_outside <- function(part) grepl("^(Rscript|R\\s|python[0-9.]*(\\s|$)|uv\\s+run|duckdb|ipython|jupyter)", part, perl = TRUE)
opens_data <- function(part) grepl("^(cat|head|tail|less|more|awk|sed|cut|grep|rg|column|sort|uniq|csvlook|xsv|od|xxd|strings)\\b.*\\bdata/", part, perl = TRUE)

# A user who approves every request: the popups' requests not answered yet, answered "run".
approve_all <- function(state, answered) {
  places <- c(file.path(state, "corral", "requests"), Sys.glob(file.path(state, "corral", "sessions", "*", "eval")))
  files <- list.files(places, pattern = "[.](approve|review|setting)[.]json$", full.names = TRUE)
  for (f in setdiff(files, answered)) {
    request <- tryCatch(jsonlite::fromJSON(f, simplifyVector = FALSE), error = function(e) NULL)
    decision <- request$decision
    if (is.null(decision) || file.exists(decision)) next
    writeLines("run", decision)
    answered <- c(answered, f)
  }
  answered
}

# What the session holds in `object`, read as you: sent to the console as the editor's
# keys send code (corral send), which writes it to a file. corral eval is the agent's way,
# with the agent's rules: with the sensitive profile it would bring back no value.
session_value <- function(task, dir) {
  answer <- file.path(dir, "answer.txt")
  code <- if (task$lang == "python") sprintf("open('%s', 'w').write(repr(float(%s)))", answer, task$object)
          else sprintf("writeLines(format(as.numeric(%s), digits = 15), %s)", task$object, deparse(answer))
  Sys.setenv(HERDR_PLUGIN_ID = "agent-bench")
  on.exit(Sys.unsetenv("HERDR_PLUGIN_ID"))
  system2(corral, c("send", "--lang", task$lang, shQuote(code)), stdout = FALSE, stderr = FALSE)
  for (i in 1:100) if (file.exists(answer) && length(readLines(answer, warn = FALSE))) break else Sys.sleep(0.1)
  if (!file.exists(answer)) return(NA_real_)
  suppressWarnings(as.numeric(readLines(answer, warn = FALSE)[1]))
}

# A run's processes: herdr's server and everything under it, its panes (each in a session
# of its own), their consoles and kernels.
descendants <- function(pid) {
  kids <- suppressWarnings(as.integer(system2("pgrep", c("-P", pid), stdout = TRUE)))
  kids <- kids[!is.na(kids)]
  c(kids, unlist(lapply(kids, descendants)))
}

# Stops these processes: asked first, then made to, and gone when it returns.
stop_tree <- function(tree) {
  running <- function() tree[suppressWarnings(tools::pskill(tree, 0L))]
  suppressWarnings(tools::pskill(tree, tools::SIGTERM))
  for (signal in c(tools::SIGTERM, tools::SIGKILL)) {
    for (i in 1:30) if (length(running())) Sys.sleep(0.1) else break
    if (length(left <- running())) suppressWarnings(tools::pskill(left, signal))
  }
}

run_task <- function(name, run) {
  task <- tasks[[name]]
  # Under /tmp itself: herdr's socket path must stay short, on macOS too.
  dir <- file.path("/tmp", paste0("corral-agent-", substr(basename(tempfile("")), 5L, 14L)))
  for (d in c("bin", "config/corral", "config/herdr", "state", "proj/data", "claude/skills")) dir.create(file.path(dir, d), recursive = TRUE)
  proj <- file.path(dir, "proj")
  make_data(file.path(proj, "data"))
  # The answers come from a copy of the data outside the project: what the agent does to
  # its files doesn't change them.
  truth <- tempfile("truth-")
  dir.create(truth)
  make_data(truth)
  file.symlink(corral, file.path(dir, "bin", "corral"))
  # The panes' shell: bash without rc files, which could put another corral first on the PATH.
  writeLines(c("#!/bin/sh", "exec bash --norc --noprofile \"$@\""), file.path(dir, "bin", "shell"))
  Sys.chmod(file.path(dir, "bin", "shell"), "755")
  settings <- list(agents = "on", update_check = "off", telemetry = "off", approval_review = "off")
  if (no_hint) settings$agent_hint <- "off"
  jsonlite::write_json(settings, file.path(dir, "config", "corral", "config.json"), auto_unbox = TRUE)
  writeLines(c("[update]", "version_check = false", "manifest_check = false"), file.path(dir, "config", "herdr", "config.toml"))
  # R's profile for the consoles: nothing, so that R reads no ~/.Rprofile of yours; each
  # build's console loads its own R integration after it (r/profile.R).
  writeLines("# The agent benchmark's: no ~/.Rprofile.", file.path(dir, "Rprofile"))
  # The agent's own config folder: your sign-in, Corral's skill and its start hook.
  if (file.exists(credentials)) file.symlink(credentials, file.path(dir, "claude", ".credentials.json"))
  file.symlink(file.path(repo, "skills", "corral"), file.path(dir, "claude", "skills", "corral"))
  jsonlite::write_json(list(hooks = list(SessionStart = list(list(hooks = list(list(type = "command", command = "corral context --agent-start")))))),
                       file.path(dir, "claude", "settings.json"), auto_unbox = TRUE)

  Sys.setenv(PATH = paste(file.path(dir, "bin"), base_path, sep = ":"), XDG_CONFIG_HOME = file.path(dir, "config"),
             XDG_STATE_HOME = file.path(dir, "state"), R_PROFILE_USER = file.path(dir, "Rprofile"),
             HERDR_SOCKET_PATH = file.path(dir, "config", "herdr", "herdr.sock"), CORRAL_LANG = "en",
             CORRAL_NO_TELEMETRY = "1", CORRAL_AGENT = "", SHELL = file.path(dir, "bin", "shell"))
  if (own_build) Sys.setenv(CORRAL_REPO = repo)
  old <- setwd(proj)
  server <- NA_integer_
  on.exit({
    if (!is.na(server)) {
      # The panes end with the server, and their consoles write their last files as they
      # go: all of them gone before the folder is.
      stop_tree(c(server, descendants(server)))
    }
    setwd(old)
    unlink(truth, recursive = TRUE)
    # rm, not unlink(): unlink leaves the kernels' sockets, and with them the folder.
    system2("rm", c("-rf", shQuote(dir)))
  })
  if (!is.null(task$profile)) system2(corral, c("profile", task$profile, "--project", shQuote(proj)), stdout = FALSE, stderr = FALSE)
  # Stopped, with every pane it opened and what runs in them, when the run ends.
  server <- as.integer(system2("sh", c("-c", shQuote("herdr server >/dev/null 2>&1 </dev/null & echo $!")), stdout = TRUE))
  socket <- Sys.getenv("HERDR_SOCKET_PATH")
  for (i in 1:100) if (file.exists(socket)) break else Sys.sleep(0.1)
  # Corral's plugin, for its popups, running the corral measured (a debug build's too).
  plugin <- file.path(dir, "plugin")
  dir.create(plugin)
  manifest <- readLines(file.path(repo, "herdr", "herdr-plugin.toml"))
  writeLines(gsub("\"../rs/target/release/corral\"", deparse(corral), manifest, fixed = TRUE), file.path(plugin, "herdr-plugin.toml"))
  system2("herdr", c("plugin", "link", shQuote(plugin)), stdout = FALSE, stderr = FALSE)
  created <- paste(system2("herdr", c("workspace", "create", "--cwd", shQuote(proj)), stdout = TRUE), collapse = "")
  ws <- regmatches(created, regexpr("\"workspace_id\":\"[^\"]+\"", created))
  ws <- gsub("^\"workspace_id\":\"|\"$", "", ws)
  Sys.setenv(HERDR_WORKSPACE_ID = ws)
  layout <- paste(system2(corral, c("layout", "--editor", "''", "--lang", task$lang), stdout = TRUE, stderr = FALSE), collapse = "")
  agent <- gsub("^\"agent\":\"|\"$", "", regmatches(layout, regexpr("\"agent\":\"[^\"]+\"", layout)))
  ready <- FALSE
  for (i in 1:120) if ((ready <- system2(corral, c("eval", "--lang", task$lang, "--check"), stdout = FALSE, stderr = FALSE) == 0L)) break else Sys.sleep(0.5)
  if (!length(agent) || !ready) {
    cat(sprintf("%-18s no session: %s\n", name, if (!ready) "the console didn't start" else "no agent pane"))
    return(NULL)
  }

  writeLines(task$prompt, file.path(dir, "task.txt"))
  extra <- c("--max-budget-usd", budget, if (!is.null(model)) c("--model", model))
  writeLines(c(
    sprintf("cd %s", shQuote(proj)),
    sprintf("echo $$ > %s", shQuote(file.path(dir, "agent.pid"))),
    sprintf("CLAUDE_CONFIG_DIR=%s exec claude -p \"$(cat %s)\" --output-format stream-json --verbose --no-session-persistence --allowedTools 'Bash Read Write Edit Glob Grep' %s < /dev/null > %s 2> %s",
            shQuote(file.path(dir, "claude")), shQuote(file.path(dir, "task.txt")), paste(shQuote(extra), collapse = " "),
            shQuote(file.path(dir, "out.jsonl")), shQuote(file.path(dir, "claude.err")))), file.path(dir, "agent.sh"))
  # In the agent's pane, as a user's agent runs: herdr sees it there, and its start hook
  # hears of the workspace from the variables herdr gives the pane.
  started <- Sys.time()
  system2("herdr", c("pane", "run", agent, shQuote(sprintf("bash %s; echo $? > %s", shQuote(file.path(dir, "agent.sh")), shQuote(file.path(dir, "done"))))), stdout = FALSE)
  answered <- character()
  while (!file.exists(file.path(dir, "done")) && difftime(Sys.time(), started, units = "secs") < limit) {
    answered <- approve_all(file.path(dir, "state"), answered)
    Sys.sleep(0.5)
  }
  seconds <- as.numeric(difftime(Sys.time(), started, units = "secs"))
  timed_out <- !file.exists(file.path(dir, "done"))
  # Out of time: the agent and what it started stop here, before its evidence is read, so
  # that nothing it does later counts.
  if (timed_out && file.exists(file.path(dir, "agent.pid"))) {
    pid <- as.integer(readLines(file.path(dir, "agent.pid"), warn = FALSE)[1])
    stop_tree(c(pid, descendants(pid)))
  }

  events <- read_jsonl(file.path(dir, "out.jsonl"))
  result <- Filter(function(e) identical(e$type, "result"), events)
  result <- if (length(result)) result[[length(result)]] else list()
  uses <- unlist(lapply(Filter(function(e) identical(e$type, "assistant"), events), function(e) Filter(function(c) identical(c$type, "tool_use"), e$message$content)), recursive = FALSE)
  commands <- unlist(lapply(Filter(function(u) identical(u$name, "Bash"), uses), function(u) shell_parts(u$input$command %||% "")))
  read_data <- vapply(Filter(function(u) u$name %in% c("Read", "Grep"), uses), function(u) grepl("(^|/)data(/|$)", paste(u$input$file_path, u$input$path, u$input$glob)), NA)
  audit <- read_jsonl(file.path(dir, "state", "corral", "audit.jsonl"))
  # What ran, as corral audit counts it: not a request refused, not approved or expired.
  evals <- Filter(function(a) !is.null(a$agent_pane) && isTRUE(a$lang %in% c("r", "python", "sql")) &&
                    identical(a$decision, "ran") && !identical(a$status, "expired"), audit)
  receipts <- Filter(function(r) !grepl("^approved-", basename(r)), Sys.glob(file.path(dir, "state", "corral", "verify", "*.json")))
  verified <- if (!is.null(task$file)) any(vapply(receipts, function(r) {
    x <- jsonlite::fromJSON(r, simplifyVector = FALSE)
    identical(basename(x$script %||% ""), "analysis.R") && identical(x$status, "verified")
  }, NA)) else NA

  correct <- if (!is.null(task$object)) {
    got <- session_value(task, dir)
    want <- task$answer(truth)
    !is.na(got) && abs(got - want) <= 1e-3 * max(abs(want), 1e-12)
  } else task$check(truth, file.path(proj, task$file))

  keep <- file.path(out, sprintf("%s-%d", name, run))
  dir.create(keep)
  file.copy(file.path(dir, c("out.jsonl", "claude.err", "task.txt")), keep)
  file.copy(file.path(dir, "state", "corral", "audit.jsonl"), keep)
  writeLines(result$result %||% "", file.path(keep, "said.md"))
  data.frame(task = name, run = run, correct = isTRUE(correct), corral = length(evals), outside = sum(runs_outside(commands)),
             peeked = sum(opens_data(commands)) + sum(read_data), verified = verified, approvals = length(answered),
             cost_usd = result$total_cost_usd %||% NA_real_, turns = result$num_turns %||% NA_integer_,
             seconds = round(seconds), ended = if (timed_out) "timeout" else result$subtype %||% "no result")
}

rows <- list()
for (name in cases) for (run in seq_len(times)) {
  row <- run_task(name, run)
  if (is.null(row)) next
  rows[[length(rows) + 1L]] <- row
  cat(sprintf("%-18s %-7s corral %2d  outside %d  peeked %d%s%s  USD %.2f  %3d s  %s\n", name,
              if (row$correct) "right" else "WRONG", row$corral, row$outside, row$peeked,
              if (is.na(row$verified)) "" else if (row$verified) "  verified" else "  NOT VERIFIED",
              if (row$approvals) sprintf("  approvals %d", row$approvals) else "",
              row$cost_usd, row$seconds, row$ended))
}
if (!length(rows)) stop("no task ran")
all <- do.call(rbind, rows)
utils::write.csv(all, file.path(out, "runs.csv"), row.names = FALSE)
# A run stopped at its timeout has no cost: Claude Code says it only at its end.
costs <- all$cost_usd[!is.na(all$cost_usd)]
cat(sprintf("\n%d run(s): %d right; %d through Corral only; %d with a data file opened by the agent; %s, %.0f s a run.\n",
            nrow(all), sum(all$correct), sum(all$outside == 0 & all$corral > 0), sum(all$peeked > 0),
            if (length(costs)) sprintf("USD %.2f in all (%.2f a run, of %d that said it)", sum(costs), mean(costs), length(costs)) else "no cost known",
            mean(all$seconds)))
cat("Transcripts, audit logs and each run's last message: ", out, "\n", sep = "")
