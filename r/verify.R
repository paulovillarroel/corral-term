# verify.R: how `corral verify` runs an R script (rs/src/verify.rs).
#
#   VERIFY_SCRIPT=<script> VERIFY_RESULT=<result.json> Rscript verify.R
#
# By the environment, taken out before the script runs, so its commandArgs() are what
# `Rscript script.R` gives it.
# It runs the script as Rscript would, in a fresh R that Corral started in a copy of the
# project: in the global environment, printing what a line at the top level prints.
# Meanwhile it records what corral eval records about an agent's request (r/corral.R):
#   - each stopifnot() the script calls and whether it held, with the same wrapper as
#     corral.R's (a Rust test keeps the two the same);
#   - its warnings;
#   - whether it drew random numbers, and whether set.seed() ran before the first draw,
#     from wherever it was called (withr's with_seed() too), since this R ends with the
#     script;
#   - the packages loaded, with their versions, and R's.
# It writes them to <result.json> without jsonlite, which a project with renv may lack.
# The JSON has the shape corral.R's request outcome has, so Corral reads it the same way.
local({
  script <- Sys.getenv("VERIFY_SCRIPT")
  result <- Sys.getenv("VERIFY_RESULT")
  Sys.unsetenv(c("VERIFY_SCRIPT", "VERIFY_RESULT"))
  # So corral verify can stop this R at its time limit, whatever started it.
  writeLines(as.character(Sys.getpid()), file.path(dirname(result), "pid"))

  checked <- list()
  check_env <- new.env()
  check_env$stopifnot <- function(..., exprs, exprObject, local = TRUE) {
    call <- sys.call()
    args <- as.list(call)[-1L]
    nm <- names(args)
    if (is.null(nm)) nm <- rep("", length(args))
    labels <- vapply(which(!nm %in% c("local", "exprObject")), function(i) {
      if (nzchar(nm[i]) && nm[i] != "exprs") nm[i] else paste(deparse(args[[i]], width.cutoff = 500L), collapse = " ")
    }, "")
    call[[1L]] <- quote(base::stopifnot)
    why <- NA_character_
    held <- FALSE
    on.exit(if (length(checked) < 100L) {
      checked[[length(checked) + 1L]] <<- list(label = paste(labels, collapse = "; "), ok = held, why = why)
    })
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
    if (length(checked)) {
      fields <- c(fields, sprintf("\"checks\":{\"label\":%s,\"ok\":%s,\"why\":%s}",
        arr(str(vapply(checked, `[[`, "", "label"))), arr(ifelse(vapply(checked, `[[`, NA, "ok"), "true", "false")),
        arr(str(vapply(checked, `[[`, "", "why")))))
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
  # A script that calls quit() still leaves its result: written as R ends.
  reg.finalizer(environment(), function(e) write_result(), onexit = TRUE)

  before <- rng_state()
  attach(check_env, name = "corral:checks", warn.conflicts = FALSE)
  tryCatch(
    withCallingHandlers(
      source(script, local = globalenv(), print.eval = TRUE),
      warning = function(w) if (length(warned) < 20L) warned <<- c(warned, conditionMessage(w))
    ),
    error = function(e) {
      status <<- "error"
      error <<- conditionMessage(e)
      call <- conditionCall(e)
      # As Rscript says it, since the run stops here.
      message("Error", if (!is.null(call)) paste0(" in ", deparse(call, width.cutoff = 60L)[1L]), ": ", conditionMessage(e))
    }
  )
  write_result()
  if (status == "error") quit(save = "no", status = 1L)
})
