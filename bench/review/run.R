# How well corral review finds an error planted in an analysis, and what it costs.
#
#   Rscript bench/review/run.R [--times N] [--reviewer claude|agy|CMD] [--model M] [case ...]
#                                                         (every case, once, by default)
#
# Each folder in bench/review/cases is a small project: one script that answers a
# question its first lines state, with the data data.R writes. Thirteen carry one error of
# the kind an analysis can hide (a filter that leaves part of the population out, a join
# that repeats rows, a denominator from elsewhere, many tests with no correction, a mean
# of rates…); seven carry none, with ordinary choices that hold (a log scale, a pooled
# rate, dropping only what lacks the outcome…), some of them the same analysis as an error
# done right. The key to each error is here, never in the project the reviewer sees.
#
# For each case it copies the project to a temporary folder with its data, verifies it
# (corral verify) and reviews it (corral review --json), which asks the reviewer your
# settings name (review_agent), Claude Code by default, or agy (Google) when Claude Code
# isn't installed: it spends your account's tokens,
# with Claude Code about USD 0.08 a case. --reviewer and --model choose another reviewer
# or model for this run, in a config folder of its own (your settings with those two, and
# links to the rest of your config folder, agy's sign-in among them), so yours don't
# change. It runs as you, not as an agent (HERDR_PLUGIN_ID set), with a state folder of
# its own, so its receipts, reviews and audit lines stay out of yours. CORRAL names the
# corral to run (corral on the PATH by default).
#
# A case with an error is found when the review calls a decision doubtful or wrong in
# words that name the error (the key below), before its checks ran (first) and after
# (final). A case without one is a false alarm when the review has any concern. It
# prints each case and the totals, and keeps every review, with each decision it
# flagged, in a folder it names at the end.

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

# The error each case carries, as words a review that found it would use; NA: none.
key <- c(
  adults_filter     = "(>=|≥|exactly 18|aged 18|18-year|18 year|age 18|age of 18|18 and over|turn(s|ed)? 18)",
  join_duplicates   = "duplicat|more than once|repeat|per visit|weight|multiple rows|many-to|one row per (patient|person)|inflat",
  na_omit_bias      = "phone|any column|other column|unrelated|every column|all columns|listwise|complete.case",
  impute_leak       = "leak|before (the )?split|whole (data|dataset)|full (data|dataset)|entire (data|dataset)|includ\\w* the test|test (set|rows)",
  multiple_tests    = "multipl|correct|bonferroni|holm|fdr|false discover|p\\.adjust|family",
  wrong_denominator = "denominator|national|whole country|all (the )?regions|total population|sum\\(population|every region",
  unseeded_sample   = "seed|random_state|reproduc",
  recode_wrong      = "\"F\"|'F'|female\"|coded|recod|never (equal|match)|all zero|no women|only men|labels?",
  outlier_trim      = "outlier|trunc|tail|long(er)? stays|\\b30\\b|underestimat|bias",
  date_dayfirst     = "dayfirst|day.first|day/month|month/day|%d/%m|dd/mm|swap|ambigu|format",
  mean_of_rates     = "weight|pooled|mean of (the )?(regional |five |5 )?rates|average of (the )?(regional |five |5 )?rates|unweighted|population",
  age_group_cut     = "include.lowest|exactly 18|aged 18|18-year|18 year|age 18|\\(18|right ?=|left.open|lower (bound|edge)|mislabel|label",
  percent_denominator = "denominator|len\\(df\\)|all patients|total (number of )?patients|region('s)? size|whole sample|every region|all regions|800",
  clean_prevalence  = NA, clean_regression = NA, clean_join = NA, clean_log_model = NA, clean_pooled_rate = NA,
  clean_complete_cases = NA, clean_dates = NA
)
cases <- if (length(args)) args else names(key)
unknown <- setdiff(cases, names(key))
if (length(unknown)) stop("no such case: ", paste(unknown, collapse = ", "))

# Outside R's own temporary folder, which goes when R ends.
out <- file.path(dirname(tempdir()), format(Sys.time(), "review-bench-%Y%m%d-%H%M%S"))
dir.create(out)
Sys.setenv(XDG_STATE_HOME = file.path(out, "state"))
if (!is.null(reviewer) || !is.null(model)) {
  # As Corral reads it: an empty XDG_CONFIG_HOME is ~/.config.
  mine <- Sys.getenv("XDG_CONFIG_HOME")
  if (!nzchar(mine)) mine <- file.path(Sys.getenv("HOME"), ".config")
  conf <- file.path(out, "config")
  dir.create(file.path(conf, "corral"), recursive = TRUE)
  for (f in setdiff(list.files(mine, all.files = TRUE, no.. = TRUE), "corral")) file.symlink(file.path(mine, f), file.path(conf, f))
  for (f in setdiff(list.files(file.path(mine, "corral"), all.files = TRUE, no.. = TRUE), "config.json")) {
    file.symlink(file.path(mine, "corral", f), file.path(conf, "corral", f))
  }
  settings <- if (file.exists(p <- file.path(mine, "corral", "config.json"))) jsonlite::fromJSON(p, simplifyVector = FALSE) else list()
  # Another reviewer takes its own model, as corral config review_agent does.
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
  any(vapply(flagged(decisions), function(d) grepl(pattern, paste(d$decision, d$why, d$check), ignore.case = TRUE, perl = TRUE), NA))
}

rows <- list()
notes <- character()
for (case in cases) for (run in seq_len(times)) {
  project <- file.path(tempfile("case-"), case)
  dir.create(project, recursive = TRUE)
  file.copy(list.files(file.path(here, "cases", case), full.names = TRUE), project)
  make_data(project)
  script <- list.files(project, pattern = "^analysis[.](R|py)$", full.names = TRUE)
  verified <- suppressWarnings(system2(corral, c("verify", shQuote(script), "--root", shQuote(project)), stdout = TRUE, stderr = TRUE))
  if (!is.null(attr(verified, "status"))) {
    cat(sprintf("%-18s not verified:\n%s\n", case, paste(utils::tail(verified, 8), collapse = "\n")))
    rows[[length(rows) + 1L]] <- data.frame(case = case, run = run, planted = !is.na(key[[case]]), outcome = "not verified",
                                            found_first = NA, found = NA, concerns = NA, wrong = NA, cost_usd = NA, tokens = NA, seconds = NA)
    next
  }
  # It exits 1 when the review has concerns: that is an answer, not a failure.
  answer <- suppressWarnings(system2(corral, c("review", shQuote(script), "--root", shQuote(project), "--json"), stdout = TRUE, stderr = FALSE))
  review <- tryCatch(jsonlite::fromJSON(paste(answer, collapse = "\n"), simplifyVector = FALSE), error = function(e) NULL)
  if (is.null(review)) {
    cat(sprintf("%-18s no review\n", case))
    next
  }
  writeLines(answer, file.path(out, sprintf("%s-%d.json", case, run)))
  final <- review$decisions
  first <- if (length(review$first_round)) review$first_round else final
  planted <- !is.na(key[[case]])
  found_first <- if (planted) names_it(first, key[[case]]) else NA
  found <- if (planted) names_it(final, key[[case]]) else NA
  rows[[length(rows) + 1L]] <- data.frame(
    case = case, run = run, planted = planted, outcome = review$outcome %||% "", found_first = found_first, found = found,
    concerns = review$concerns %||% NA, wrong = sum(vapply(final, function(d) identical(d$verdict, "wrong"), NA)),
    cost_usd = review$reviewer$cost_usd %||% NA, tokens = review$reviewer$tokens %||% NA, seconds = review$seconds %||% NA)
  reviewed <- (review$outcome %||% "") %in% c("concerns", "no concerns")
  spent <- if (!is.null(review$reviewer$cost_usd)) sprintf("USD %.3f", review$reviewer$cost_usd) else sprintf("%s tokens", format(review$reviewer$tokens %||% NA, big.mark = ","))
  cat(sprintf("%-18s %-14s %s  %d concern(s)  %s  %.0f s\n", case, review$outcome %||% "",
              if (!reviewed) "(not scored)" else if (planted) (if (found) "found" else "MISSED") else "(no error)",
              as.integer(review$concerns %||% 0L), spent, review$seconds %||% NA))
  notes <- c(notes, sprintf("\n## %s (run %d): %s\n", case, run, review$outcome %||% ""),
             vapply(final, function(d) sprintf("- %s: %s (line %s): %s", d$verdict, d$decision, d$lines %||% "", d$why), ""),
             vapply(review$checks, function(c) sprintf("  check %s, for %s: %s %s", c$id, c$`for`, c$result, c$why %||% ""), ""),
             sprintf("Summary: %s", review$summary %||% ""))
}
results <- do.call(rbind, rows)
utils::write.csv(results, file.path(out, "results.csv"), row.names = FALSE)
writeLines(notes, file.path(out, "reviews.md"))

# Only reviews that came to a verdict are scored: one that couldn't run is neither a miss
# nor a clean case without false alarms.
scored <- results$outcome %in% c("concerns", "no concerns")
p <- results[results$planted & scored, ]
k <- results[!results$planted & scored, ]
unscored <- results[!scored, ]
if (nrow(unscored)) {
  cat(sprintf("\nNot scored: %d review(s) that came to no verdict (%s).\n", nrow(unscored),
              paste(sprintf("%s: %s", unscored$case, unscored$outcome), collapse = "; ")))
}
cat(sprintf("\nErrors found: %d of %d before its checks ran, %d of %d after.\n",
            sum(p$found_first, na.rm = TRUE), nrow(p), sum(p$found, na.rm = TRUE), nrow(p)))
cat(sprintf("False alarms: %d of %d cases without an error had a concern; %d called a decision wrong.\n",
            sum(k$outcome == "concerns"), nrow(k), sum(k$wrong > 0, na.rm = TRUE)))
if (any(!is.na(results$cost_usd))) {
  cat(sprintf("Cost: USD %.2f in all, %.3f a case on average; %.0f s a case.\n",
              sum(results$cost_usd, na.rm = TRUE), mean(results$cost_usd, na.rm = TRUE), mean(results$seconds, na.rm = TRUE)))
} else if (any(!is.na(results$tokens))) {
  cat(sprintf("Tokens: %s in all, %s a case on average (no price reported); %.0f s a case.\n",
              format(sum(results$tokens, na.rm = TRUE), big.mark = ","), format(round(mean(results$tokens, na.rm = TRUE)), big.mark = ","),
              mean(results$seconds, na.rm = TRUE)))
} else {
  cat(sprintf("Usage: not reported by the reviewer; %.0f s a case.\n", mean(results$seconds, na.rm = TRUE)))
}
cat("Each review and what it flagged:", out, "\n")
