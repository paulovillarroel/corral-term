# verify.R: how `corral verify` runs an R script (rs/src/verify.rs).
#
#   R_PROFILE_USER=verify.R VERIFY_RESULT=<result.json> [VERIFY_PROFILE=<.Rprofile>] Rscript <script>
#
# The profile R reads as it starts, so the script runs as `Rscript script.R` runs it, in a
# fresh R that Corral started in a copy of the project: its commandArgs() name it, and
# sys.nframe() is 0 at its top level, as a script that calls main() only then needs. The
# project's own .Rprofile (VERIFY_PROFILE, renv's activation), never ~/.Rprofile, runs first.
# The environment variables are taken out before the script runs.
# Meanwhile it records what corral eval records about an agent's request (r/corral.R):
#   - each stopifnot() the script calls and whether it held, with the same wrapper as
#     corral.R's (a Rust test keeps the two the same);
#   - its warnings;
#   - whether it drew random numbers, and whether set.seed() ran before the first draw,
#     from wherever it was called (withr's with_seed() too), since this R ends with the
#     script;
#   - the packages loaded, with their versions, and R's.
# It writes them to <result.json> without jsonlite, which a project with renv may lack,
# as R ends: after the script's last line, a quit() or an error.
# The JSON has the shape corral.R's request outcome has, so Corral reads it the same way.
invisible(local({
  result <- Sys.getenv("VERIFY_RESULT")
  profile <- Sys.getenv("VERIFY_PROFILE")
  Sys.unsetenv(c("VERIFY_RESULT", "VERIFY_PROFILE", "R_PROFILE_USER"))
  # So corral verify can stop this R at its time limit, whatever started it.
  writeLines(as.character(Sys.getpid()), file.path(dirname(result), "pid"))
  # As R reads a profile: in the global environment, an error in it said and R going on.
  if (nzchar(profile)) {
    tryCatch(source(profile, local = globalenv()),
             error = function(e) message("Error in ", basename(profile), ": ", conditionMessage(e)))
  }

  # As corral.R records them (a test checks they match): the first 100, then counted,
  # with the last one that failed.
  checked <- list()
  checks_more <- c(held = 0L, failed = 0L)
  last_failed <- NULL
  keep_check <- function(label, ok, why) {
    if (length(checked) < 100L) {
      checked[[length(checked) + 1L]] <<- list(label = label, ok = ok, why = why)
    } else {
      checks_more[[if (ok) "held" else "failed"]] <<- checks_more[[if (ok) "held" else "failed"]] + 1L
      if (!ok) last_failed <<- list(label = label, ok = ok, why = why)
    }
  }
  check_env <- new.env()
  check_env$stopifnot <- function(..., exprs, exprObject, local = TRUE) {
    call <- sys.call()
    call[[1L]] <- quote(base::stopifnot)
    # Given as exprs or exprObject, base's stopifnot calls stopifnot again with the
    # conditions, which comes back here and is recorded then, once.
    if (!missing(exprs) || !missing(exprObject)) return(invisible(eval(call, parent.frame())))
    args <- as.list(sys.call())[-1L]
    nm <- names(args)
    if (is.null(nm)) nm <- rep("", length(args))
    labels <- vapply(which(nm != "local"), function(i) {
      if (nzchar(nm[i])) nm[i] else paste(deparse(args[[i]], width.cutoff = 500L), collapse = " ")
    }, "")
    why <- NA_character_
    held <- FALSE
    on.exit(keep_check(paste(labels, collapse = "; "), held, why))
    withCallingHandlers(eval(call, parent.frame()), error = function(e) why <<- conditionMessage(e))
    held <- TRUE
    invisible()
  }

  # Seeded only when the first set.seed() came before any draw: one drawn before it
  # isn't reproducible.
  seeded <- FALSE
  drew_first <- FALSE
  mark <- function() {
    if (!seeded && !identical(before, rng_state())) drew_first <<- TRUE
    seeded <<- TRUE
  }
  suppressMessages(trace("set.seed", tracer = bquote(.(mark)()), print = FALSE, where = baseenv()))
  rng_state <- function() {
    genv <- globalenv()
    if (exists(".Random.seed", envir = genv, inherits = FALSE)) get(".Random.seed", envir = genv) else NULL
  }
  not_listed <- c("base", "compiler", "datasets", "grDevices", "graphics", "grid", "methods", "parallel",
                  "splines", "stats", "stats4", "tcltk", "tools", "utils")
  warned <- character()
  status <- "ok"
  error <- NULL

  # JSON by hand: strings escaped as JSON wants them, other control characters dropped.
  str <- function(x) {
    x <- enc2utf8(as.character(x))
    x <- gsub("\\", "\\\\", x, fixed = TRUE)
    x <- gsub("\"", "\\\"", x, fixed = TRUE)
    x <- gsub("\n", "\\n", x, fixed = TRUE)
    x <- gsub("\r", "\\r", x, fixed = TRUE)
    x <- gsub("\t", "\\t", x, fixed = TRUE)
    x <- gsub("[\\x01-\\x1f\\x7f]", "", x, perl = TRUE)
    ifelse(is.na(x), "null", paste0("\"", x, "\""))
  }
  arr <- function(x) paste0("[", paste(x, collapse = ","), "]")
  written <- FALSE
  write_result <- function() {
    if (written) return(invisible())
    written <<- TRUE
    fields <- c(sprintf("\"status\":%s", str(status)), sprintf("\"version\":%s", str(paste(R.version$major, R.version$minor, sep = "."))))
    if (!is.null(error)) fields <- c(fields, sprintf("\"error\":%s", str(error)))
    rows <- c(checked, if (!is.null(last_failed)) list(last_failed))
    if (length(rows)) {
      more <- checks_more - c(0L, !is.null(last_failed))
      fields <- c(fields, sprintf("\"checks\":{\"label\":%s,\"ok\":%s,\"why\":%s%s}",
        arr(str(vapply(rows, `[[`, "", "label"))), arr(ifelse(vapply(rows, `[[`, NA, "ok"), "true", "false")),
        arr(str(vapply(rows, `[[`, "", "why"))),
        if (any(more > 0L)) sprintf(",\"more\":{\"held\":%d,\"failed\":%d}", more[[1L]], more[[2L]]) else ""))
    }
    if (length(warned)) fields <- c(fields, sprintf("\"warnings\":%s", arr(str(warned))))
    if (!identical(before, rng_state())) fields <- c(fields, sprintf("\"random\":%s", str(if (seeded && !drew_first) "seeded" else "unseeded")))
    ns <- sort(setdiff(loadedNamespaces(), not_listed))
    v <- vapply(ns, function(n) tryCatch(as.character(getNamespaceVersion(n)), error = function(e) ""), "")
    fields <- c(fields, sprintf("\"loaded\":{\"name\":%s,\"version\":%s}", arr(str(c("R", ns))),
                                arr(str(c(paste(R.version$major, R.version$minor, sep = "."), v)))))
    tmp <- paste0(result, ".tmp")
    writeLines(paste0("{", paste(fields, collapse = ","), "}"), tmp, useBytes = TRUE)
    file.rename(tmp, result)
  }
  # Written as R ends, however it does: Rscript itself says an error and exits with 1.
  reg.finalizer(environment(), function(e) write_result(), onexit = TRUE)

  before <- rng_state()
  attach(check_env, name = "corral:checks", warn.conflicts = FALSE)
  # Below every handler the script sets: the warnings it doesn't muffle and the error that
  # stops it, not the ones it catches.
  globalCallingHandlers(
    warning = function(w) if (length(warned) < 20L) warned <<- c(warned, conditionMessage(w)),
    error = function(e) {
      status <<- "error"
      error <<- conditionMessage(e)
    }
  )
}))
