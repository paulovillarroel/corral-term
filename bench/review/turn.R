# How well the review of an agent's turn finds an error planted in an analysis an agent
# ran from the chat, and what it costs.
#
#   Rscript bench/review/turn.R [--times N] [--reviewer claude|agy|CMD] [--model M] [case ...]
#
# The same cases and keys as run.R, which reviews them as scripts. Here each case is the
# turn an agent would run to answer the question the script's first lines state: each
# top-level statement a block, run one after another in one session (R here, Python with
# the case's packages through uv), with what Corral's console records of it (the tables
# that appeared, went away or changed, by their shape; warnings; an error). What writes
# the results' files is left out, as a chat answer shows them instead. The blocks go to
# corral _turn-review --entries, the review the end-of-turn hook gives, with the question
# as the user's request. It runs no checks: a turn review has none.
#
# A case with an error is found when the review calls a decision doubtful or wrong in
# words that name the error. A case without one is a false alarm when the review has any
# concern. It also says whether the turn would have been reviewed (every one of these
# does more than look), and whether the earlier trigger, only what Corral's record names
# (dropping, inventing or sampling data; a model or a test; rows of a table that was
# there; a file), would have reviewed it. It spends the reviewer's tokens, as run.R does.

args <- commandArgs(trailingOnly = TRUE)
times <- 1L
if (length(i <- which(args == "--times"))) {
  times <- as.integer(args[i + 1L])
  args <- args[-c(i, i + 1L)]
}
reviewer <- model <- NULL
if (length(i <- which(args == "--reviewer"))) {
  reviewer <- args[i + 1L]
  args <- args[-c(i, i + 1L)]
}
if (length(i <- which(args == "--model"))) {
  model <- args[i + 1L]
  args <- args[-c(i, i + 1L)]
}
if (!requireNamespace("jsonlite", quietly = TRUE)) stop("the benchmark reads the reviews with jsonlite: install.packages(\"jsonlite\")")
here <- dirname(normalizePath(sub("^--file=", "", grep("^--file=", commandArgs(FALSE), value = TRUE)[1L])))
source(file.path(here, "data.R"))
corral <- Sys.getenv("CORRAL", "corral")
Sys.setenv(HERDR_PLUGIN_ID = "review-bench")

# The keys, as run.R has them.
run_r <- readLines(file.path(here, "run.R"))
eval(parse(text = run_r[grep("^key <- c\\(", run_r):grep("^\\)$", run_r)[1L]]))
cases <- if (length(args)) args else names(key)
unknown <- setdiff(cases, names(key))
if (length(unknown)) stop("no such case: ", paste(unknown, collapse = ", "))

out <- file.path(dirname(tempdir()), format(Sys.time(), "turn-bench-%Y%m%d-%H%M%S"))
dir.create(out)
Sys.setenv(XDG_STATE_HOME = file.path(out, "state"))
if (!is.null(reviewer) || !is.null(model)) {
  mine <- Sys.getenv("XDG_CONFIG_HOME")
  if (!nzchar(mine)) mine <- file.path(Sys.getenv("HOME"), ".config")
  conf <- file.path(out, "config")
  dir.create(file.path(conf, "corral"), recursive = TRUE)
  for (f in setdiff(list.files(mine, all.files = TRUE, no.. = TRUE), "corral")) file.symlink(file.path(mine, f), file.path(conf, f))
  for (f in setdiff(list.files(file.path(mine, "corral"), all.files = TRUE, no.. = TRUE), "config.json")) {
    file.symlink(file.path(mine, "corral", f), file.path(conf, "corral", f))
  }
  settings <- if (file.exists(p <- file.path(mine, "corral", "config.json"))) jsonlite::fromJSON(p, simplifyVector = FALSE) else list()
  if (!is.null(reviewer)) {
    settings$review_agent <- reviewer
    settings$review_model <- NULL
  }
  if (!is.null(model)) settings$review_model <- model
  jsonlite::write_json(settings, file.path(conf, "corral", "config.json"), auto_unbox = TRUE)
  Sys.setenv(XDG_CONFIG_HOME = conf)
}
flagged <- function(decisions) Filter(function(d) isTRUE(d$verdict %in% c("doubtful", "wrong")), decisions)
names_it <- function(decisions, pattern) {
  any(vapply(flagged(decisions), function(d) grepl(pattern, paste(d$decision, d$why), ignore.case = TRUE, perl = TRUE), NA))
}

# The question the script's first comment lines state: the user's request.
question <- function(script) {
  l <- readLines(script)
  n <- which(!grepl("^#", l))[1L] - 1L
  paste(sub("^#\\s?", "", l[seq_len(n)]), collapse = " ")
}

# An R case's blocks, run in one session as corral eval runs them, as audit log lines.
r_blocks <- function(script, project, file) {
  lines <- readLines(script)
  exprs <- parse(script, keep.source = TRUE)
  refs <- attr(exprs, "srcref")
  env <- new.env(parent = globalenv())
  shape_of <- function(x) if (is.data.frame(x)) c(nrow(x), ncol(x)) else if (is.matrix(x)) dim(x)
  shapes <- function() {
    s <- lapply(mget(ls(env), envir = env), function(x) if (!is.null(d <- shape_of(x))) list(dim = d, value = x))
    s[!vapply(s, is.null, NA)]
  }
  previous_end <- 0L
  entries <- character()
  old <- setwd(project)
  on.exit(setwd(old))
  for (i in seq_along(exprs)) {
    start <- refs[[i]][1L]
    end <- refs[[i]][3L]
    # The comments just above it, not the question at the top.
    while (i > 1L && start - 1L > previous_end && grepl("^\\s*#", lines[start - 1L])) start <- start - 1L
    code <- paste(lines[start:end], collapse = "\n")
    previous_end <- end
    if (grepl("write\\.csv|dir\\.create|saveRDS|write_csv", code)) next
    before <- shapes()
    warns <- character()
    status <- tryCatch(withCallingHandlers({
      utils::capture.output(eval(parse(text = code), envir = env))
      "ok"
    }, warning = function(w) {
      warns <<- c(warns, conditionMessage(w))
      invokeRestart("muffleWarning")
    }), error = function(e) "error")
    after <- shapes()
    changed <- Filter(function(n) !identical(before[[n]], after[[n]]), sort(union(names(before), names(after))))
    changes <- lapply(changed, function(n) list(name = n, before = before[[n]]$dim, after = after[[n]]$dim))
    entry <- list(time = format(Sys.time(), "%Y-%m-%d %H:%M:%S"), decision = "ran", lang = "r", agent_pane = "bench",
                  code = paste0(code, "\n"), status = status)
    if (length(changes)) entry$changes <- changes
    if (length(warns)) entry$warnings <- as.list(utils::head(warns, 20L))
    entries <- c(entries, jsonlite::toJSON(entry, auto_unbox = TRUE, null = "null"))
  }
  writeLines(entries, file)
}

rows <- list()
notes <- character()
for (case in cases) for (run in seq_len(times)) {
  project <- file.path(tempfile("case-"), case)
  dir.create(project, recursive = TRUE)
  file.copy(list.files(file.path(here, "cases", case), full.names = TRUE), project)
  make_data(project)
  script <- list.files(project, pattern = "^analysis[.](R|py)$", full.names = TRUE)
  blocks <- file.path(out, sprintf("%s-%d-blocks.jsonl", case, run))
  if (grepl("[.]py$", script)) {
    ran <- suppressWarnings(system2("uv", c("run", "--quiet", "--no-config", "--project", shQuote(project), "--directory", shQuote(project),
                                            "python", "-I", shQuote(file.path(here, "turn_blocks.py")), shQuote(script), shQuote(blocks)),
                                    stdout = TRUE, stderr = TRUE))
    if (!is.null(attr(ran, "status"))) {
      cat(sprintf("%-20s its blocks didn't run:\n%s\n", case, paste(utils::tail(ran, 8), collapse = "\n")))
      next
    }
  } else {
    r_blocks(script, project, blocks)
  }
  # The project as the reviewer would find it: the data, not the script.
  file.remove(script)
  answer <- suppressWarnings(system2(corral, c("_turn-review", "--entries", shQuote(blocks), "--request", shQuote(question(file.path(here, "cases", case, basename(script)))),
                                               "--root", shQuote(project)), stdout = TRUE, stderr = FALSE))
  review <- tryCatch(jsonlite::fromJSON(paste(answer, collapse = "\n"), simplifyVector = FALSE), error = function(e) NULL)
  if (is.null(review)) {
    cat(sprintf("%-20s no review\n", case))
    next
  }
  writeLines(answer, file.path(out, sprintf("%s-%d.json", case, run)))
  planted <- !is.na(key[[case]])
  found <- if (planted) names_it(review$decisions, key[[case]]) else NA
  why <- unlist(review$reviewed_for)
  earlier <- any(!grepl(": more than looking$", why))
  rows[[length(rows) + 1L]] <- data.frame(
    case = case, run = run, planted = planted, needed = isTRUE(review$needed), earlier_trigger = earlier,
    outcome = review$outcome %||% "", found = found, concerns = review$concerns %||% NA,
    wrong = sum(vapply(review$decisions, function(d) identical(d$verdict, "wrong"), NA)),
    cost_usd = review$cost_usd %||% NA, tokens = review$tokens %||% NA, seconds = review$seconds %||% NA)
  reviewed <- (review$outcome %||% "") %in% c("concerns", "no concerns")
  spent <- if (!is.null(review$cost_usd)) sprintf("USD %.3f", review$cost_usd) else sprintf("%s tokens", format(review$tokens %||% NA, big.mark = ","))
  cat(sprintf("%-20s %-14s %-12s %d concern(s)  %s  %.0f s%s\n", case, review$outcome %||% "",
              if (!reviewed) "(not scored)" else if (planted) (if (found) "found" else "MISSED") else "(no error)",
              as.integer(review$concerns %||% 0L), spent, review$seconds %||% NA, if (earlier) "" else "  [earlier trigger: not reviewed]"))
  notes <- c(notes, sprintf("\n## %s (run %d): %s\n", case, run, review$outcome %||% ""),
             vapply(review$decisions, function(d) sprintf("- %s: %s (%s): %s", d$verdict, d$decision, d$lines %||% "", d$why), ""),
             sprintf("Summary: %s", review$summary %||% ""))
}
results <- do.call(rbind, rows)
utils::write.csv(results, file.path(out, "results.csv"), row.names = FALSE)
writeLines(notes, file.path(out, "reviews.md"))

scored <- results$outcome %in% c("concerns", "no concerns")
p <- results[results$planted & scored, ]
k <- results[!results$planted & scored, ]
if (any(!scored)) {
  cat(sprintf("\nNot scored: %d review(s) that came to no verdict (%s).\n", sum(!scored),
              paste(sprintf("%s: %s", results$case[!scored], results$outcome[!scored]), collapse = "; ")))
}
cat(sprintf("\nReviewed: %d of %d turns; the earlier trigger would have reviewed %d, and %d of the %d with an error.\n",
            sum(results$needed), nrow(results), sum(results$earlier_trigger), sum(results$earlier_trigger & results$planted), sum(results$planted)))
cat(sprintf("Errors found: %d of %d.\n", sum(p$found, na.rm = TRUE), nrow(p)))
cat(sprintf("False alarms: %d of %d turns without an error had a concern; %d called a decision wrong.\n",
            sum(k$outcome == "concerns"), nrow(k), sum(k$wrong > 0, na.rm = TRUE)))
if (any(!is.na(results$cost_usd))) {
  cat(sprintf("Cost: USD %.2f in all, %.3f a turn on average; %.0f s a turn.\n",
              sum(results$cost_usd, na.rm = TRUE), mean(results$cost_usd, na.rm = TRUE), mean(results$seconds, na.rm = TRUE)))
} else if (any(!is.na(results$tokens))) {
  cat(sprintf("Tokens: %s in all, %s a turn on average (no price reported); %.0f s a turn.\n",
              format(sum(results$tokens, na.rm = TRUE), big.mark = ","), format(round(mean(results$tokens, na.rm = TRUE)), big.mark = ","),
              mean(results$seconds, na.rm = TRUE)))
}
cat("Each review and what it flagged:", out, "\n")
