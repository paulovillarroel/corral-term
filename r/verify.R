# verify.R: how `corral verify` (rs/src/verify.rs) and `corral run` (rs/src/jobs.rs) run an
# R script.
#
#   R_PROFILE_USER=verify.R VERIFY_RESULT=<result.json> [VERIFY_PROFILE=<.Rprofile>] Rscript <script>
#
# The profile R reads as it starts, so the script runs as `Rscript script.R` runs it, in a
# fresh R that Corral started (for corral verify, in a copy of the project): its
# commandArgs() name it, and sys.nframe() is 0 at its top level, as a script that calls
# main() only then needs. VERIFY_PROFILE runs first: for corral verify the project's own
# .Rprofile (renv's activation), never ~/.Rprofile; for corral run the one R would read.
# The environment variables are taken out before the script runs.
# Meanwhile it records what corral eval records about an agent's request (r/corral.R):
#   - each stopifnot() the script calls and whether it held, with the same wrapper as
#     corral.R's (a Rust test keeps the two the same);
#   - its warnings;
#   - whether it drew random numbers, and whether set.seed() ran before the first draw,
#     from wherever it was called (withr's with_seed() too), since this R ends with the
#     script;
#   - the packages loaded, with their versions, and R's;
#   - the shape of the objects the script leaves: each one's class, a data frame's rows,
#     columns and their types, an array's dimensions, a list's length; no values;
#   - with VERIFY_PATHS (corral run), the whole paths its variables hold, where Corral
#     looks for what it wrote outside the project;
#   - with VERIFY_KEEP (corral run --keep), the objects it names, saved in the kept folder
#     next to the result, for the console's corral_kept().
# R reads a script as it runs it, so one edited meanwhile would go on with its new lines:
# corral run gives R a copy, and VERIFY_SCRIPT is the script's own path, which commandArgs()
# then gives, as with Rscript.
# With VERIFY_CHECKS, a folder of checks a reviewer proposed (corral review), each file
# runs after the script ended without an error, on its own, in an R forked for it
# (parallel's mcparallel), so what one changes (a data.table in place, an environment) no
# other sees: whether it held (no error, and not FALSE), and R's message if not.
# It writes them to <result.json> without jsonlite, which a project with renv may lack,
# as R ends: after the script's last line, a quit() or an error.
# The JSON has the shape corral.R's request outcome has, so Corral reads it the same way.
invisible(local({
  result <- Sys.getenv("VERIFY_RESULT")
  profile <- Sys.getenv("VERIFY_PROFILE")
  checks_dir <- Sys.getenv("VERIFY_CHECKS")
  want_paths <- nzchar(Sys.getenv("VERIFY_PATHS"))
  keep <- strsplit(Sys.getenv("VERIFY_KEEP"), ",", fixed = TRUE)[[1L]]
  script <- Sys.getenv("VERIFY_SCRIPT")
  Sys.unsetenv(c("VERIFY_RESULT", "VERIFY_PROFILE", "VERIFY_CHECKS", "VERIFY_PATHS", "VERIFY_KEEP", "VERIFY_SCRIPT", "R_PROFILE_USER"))
  # So corral verify can stop this R at its time limit, whatever started it.
  writeLines(as.character(Sys.getpid()), file.path(dirname(result), "pid"))
  if (nzchar(script)) local({
    given <- base::commandArgs
    at <- match("--file=", substr(given(), 1L, 7L))
    # As Rscript writes it, spaces included.
    named <- paste0("--file=", gsub(" ", "~+~", script, fixed = TRUE))
    unlockBinding("commandArgs", baseenv())
    assign("commandArgs", function(trailingOnly = FALSE) {
      args <- given(trailingOnly)
      if (!trailingOnly && !is.na(at)) args[[at]] <- named
      args
    }, envir = baseenv())
    lockBinding("commandArgs", baseenv())
  })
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
  num <- function(x) if (length(x) == 1L && is.numeric(x) && is.finite(x)) format(x, scientific = FALSE) else "null"
  # An object by its shape alone, 60 columns of a data frame's.
  shape <- function(n) {
    f <- sprintf("\"name\":%s", str(n))
    tryCatch({
      x <- get(n, envir = globalenv())
      f <- c(f, sprintf("\"class\":%s", str(class(x)[1L])))
      f <- c(f, if (is.data.frame(x)) {
        cols <- utils::head(names(x), 60L)
        types <- vapply(cols, function(k) class(x[[k]])[1L], "")
        c(sprintf("\"rows\":%s", num(nrow(x))), sprintf("\"cols\":%s", num(ncol(x))),
          sprintf("\"columns\":%s", arr(sprintf("{\"name\":%s,\"type\":%s}", str(cols), str(types)))))
      } else if (!is.null(dim(x))) {
        sprintf("\"dim\":%s", arr(vapply(dim(x), num, "")))
      } else {
        sprintf("\"length\":%s", num(length(x)))
      })
    }, error = function(e) NULL)
    paste0("{", paste(f, collapse = ","), "}")
  }
  # The objects the script leaves: the first 50.
  shapes <- function() {
    env <- globalenv()
    names <- Filter(function(n) !is.function(get(n, envir = env)), sort(ls(env)))
    arr(vapply(utils::head(names, 50L), shape, ""))
  }
  # The objects corral run --keep names, each in a file of its own, kept/<n>.rds, written
  # whole or not at all: its shape, or why it isn't there. One with an external pointer is
  # saved and marked: a model of lme4's has one and comes back whole, an Arrow table not. A
  # data.table's own (a pointer, with another inside) is no reason to mark it.
  save_kept <- function() {
    own <- if ("data.table" %in% loadedNamespaces()) attr(data.table::data.table(), ".internal.selfref")
    one <- function(i) {
      n <- keep[[i]]
      if (!exists(n, envir = globalenv(), inherits = FALSE)) return("{\"why\":\"missing\"}")
      file <- file.path(dirname(result), "kept", paste0(i, ".rds"))
      tmp <- paste0(file, ".tmp")
      tryCatch({
        x <- get(n, envir = globalenv())
        if (inherits(x, "DBIConnection") || inherits(x, "connection") || typeof(x) == "externalptr") return("{\"why\":\"connection\"}")
        pointer <- FALSE
        inside <- FALSE
        saveRDS(x, tmp, compress = FALSE, refhook = function(r) {
          if (typeof(r) == "externalptr") {
            if (!is.null(own) && identical(r, own)) inside <<- TRUE else if (inside) inside <<- FALSE else pointer <<- TRUE
          }
          NULL
        })
        if (!file.rename(tmp, file)) stop("file.rename")
        if (pointer) sub("}$", ",\"pointer\":true}", shape(n)) else shape(n)
      }, error = function(e) {
        unlink(tmp)
        sprintf("{\"why\":\"error\",\"error\":%s}", str(conditionMessage(e)))
      })
    }
    arr(vapply(seq_along(keep), one, ""))
  }
  # The whole paths the script's variables hold, each a single string, as corral.R gives
  # them for a session's (vars.json), and here the hidden ones (.x) too.
  paths <- function() {
    env <- globalenv()
    found <- unlist(lapply(sort(ls(env, all.names = TRUE)), function(n) {
      x <- tryCatch(get(n, envir = env), error = function(e) NULL)
      if (is.character(x) && length(x) == 1L && !is.na(x) && nchar(x) < 1000L && grepl("^(/|~/)", x)) as.character(x)[[1L]]
    }))
    utils::head(unique(as.character(found)), 200L)
  }
  # A reviewer's checks, after the script: each on its own, none changing the others' objects.
  reviewed <- NULL
  run_checks <- function() {
    files <- sort(list.files(checks_dir, pattern = "[.]R$", full.names = TRUE))
    ids <- sub("[.]R$", "", basename(files))
    ok <- logical(length(files))
    why <- rep(NA_character_, length(files))
    once <- function(code) tryCatch({
      value <- suppressWarnings(eval(parse(text = code, keep.source = FALSE), envir = new.env(parent = globalenv())))
      if (isFALSE(value)) list(ok = FALSE, why = "it gave FALSE") else list(ok = TRUE, why = NA_character_)
    }, error = function(e) list(ok = FALSE, why = conditionMessage(e)))
    forks <- .Platform$OS.type == "unix"
    for (i in seq_along(files)) {
      cat("\n# Check ", ids[i], " (corral review)\n", sep = "")
      code <- readLines(files[i], encoding = "UTF-8", warn = FALSE)
      res <- if (forks) {
        job <- parallel::mcparallel(once(code), silent = FALSE)
        got <- parallel::mccollect(job)[[1L]]
        if (is.list(got) && is.logical(got$ok)) got else list(ok = FALSE, why = "the check ended its process")
      } else once(code)
      ok[i] <- isTRUE(res$ok)
      why[i] <- if (ok[i]) NA_character_ else as.character(res$why)
    }
    reviewed <<- sprintf("{\"id\":%s,\"ok\":%s,\"why\":%s}", arr(str(ids)), arr(ifelse(ok, "true", "false")), arr(str(why)))
  }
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
    objects <- tryCatch(shapes(), error = function(e) NULL)
    if (!is.null(objects)) fields <- c(fields, sprintf("\"objects\":%s", objects))
    if (want_paths) {
      named <- tryCatch(paths(), error = function(e) character())
      if (length(named)) fields <- c(fields, sprintf("\"paths\":%s", arr(str(named))))
    }
    if (length(keep)) fields <- c(fields, sprintf("\"kept\":%s", save_kept()))
    if (!is.null(reviewed)) fields <- c(fields, sprintf("\"review_checks\":%s", reviewed))
    tmp <- paste0(result, ".tmp")
    writeLines(paste0("{", paste(fields, collapse = ","), "}"), tmp, useBytes = TRUE)
    file.rename(tmp, result)
  }
  # Written as R ends, however it does: Rscript itself says an error and exits with 1.
  # A reviewer's checks run then, after a script that ended without an error; the script's
  # own checks are recorded, a reviewer's apart.
  reg.finalizer(environment(), function(e) {
    if ("corral:checks" %in% search()) detach("corral:checks")
    if (status == "ok" && nzchar(checks_dir) && dir.exists(checks_dir)) {
      tryCatch(run_checks(), error = function(e) message("Error in the review's checks: ", conditionMessage(e)))
    }
    write_result()
  }, onexit = TRUE)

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
