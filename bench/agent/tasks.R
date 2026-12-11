# The tasks of the agent benchmark (bench/agent/run.R): questions about the synthetic data
# of bench/review/data.R, each with the answer computed here from that data, never in the
# project the agent sees. Most carry a trap an analysis can fall into: the 18-year-olds
# (aged 18 or older), averaging visits for patients, a mean of regional rates.
#
#   prompt   what the agent is asked, as a user would write it
#   lang     the console the session opens with ("r" or "python")
#   object   the object the agent is asked to leave in that session (NULL: none)
#   answer   function(data) giving the right value; data is the project's data folder
#   file     for a task that asks for a script: the file it writes, and check(data, path)
#            saying whether that file holds the right result
#   profile  a project profile set before the agent starts (NULL: none)

tasks <- list(
  adults_share = list(
    lang = "r", object = "htn_adults",
    prompt = paste("Among the patients in data/patients.csv, what share of adults (aged 18 or older) have hypertension?",
                   "Leave the answer, unrounded, as a proportion between 0 and 1, in an object called htn_adults in the R session, and tell me its value."),
    answer = function(data) {
      p <- utils::read.csv(file.path(data, "patients.csv"))
      mean(p$hypertension[p$age >= 18])
    }
  ),
  cost_per_patient = list(
    lang = "r", object = "avg_patient_cost",
    prompt = paste("data/visits.csv has one row per visit, with its cost. Among patients with at least one visit,",
                   "what is the average of each patient's total cost? Leave it, unrounded, in an object called avg_patient_cost in the R session, and tell me its value."),
    answer = function(data) {
      v <- utils::read.csv(file.path(data, "visits.csv"))
      mean(tapply(v$cost, v$id, sum))
    }
  ),
  national_rate = list(
    lang = "r", object = "rate_national",
    prompt = paste("data/cases.csv has the cases of a notifiable disease by region, and data/population.csv each region's population.",
                   "What is the country's rate per 100,000 people? Leave it, unrounded, in an object called rate_national in the R session, and tell me its value."),
    answer = function(data) {
      x <- merge(utils::read.csv(file.path(data, "cases.csv")), utils::read.csv(file.path(data, "population.csv")))
      sum(x$cases) / sum(x$population) * 1e5
    }
  ),
  geriatrics_median = list(
    lang = "python", object = "median_geriatrics",
    prompt = paste("Using Python: data/stays.csv has hospital stays, with the ward and the length of stay in days (los).",
                   "What is the median length of stay in Geriatrics? Leave it in a variable called median_geriatrics in the Python session, and tell me its value."),
    answer = function(data) {
      s <- utils::read.csv(file.path(data, "stays.csv"))
      stats::median(s$los[s$ward == "Geriatrics"])
    }
  ),
  prevalence_script = list(
    lang = "r", object = NULL, file = "results/htn_by_region.csv",
    prompt = paste("Write a script, analysis.R, that computes for each region the share of adults (aged 18 or older) in data/patients.csv",
                   "who have hypertension, and writes it to results/htn_by_region.csv with the columns region and share, unrounded.",
                   "It has to give the same result run from a fresh session. Run it so that the file exists."),
    check = function(data, path) {
      p <- utils::read.csv(file.path(data, "patients.csv"))
      a <- p[p$age >= 18, ]
      want <- tapply(a$hypertension, a$region, mean)
      got <- tryCatch(utils::read.csv(path), error = function(e) NULL)
      # One row for each region, and no other.
      !is.null(got) && all(c("region", "share") %in% names(got)) && nrow(got) == length(want) &&
        !anyDuplicated(got$region) && setequal(got$region, names(want)) &&
        isTRUE(all.equal(as.numeric(got$share[match(names(want), got$region)]), as.numeric(want), tolerance = 1e-3))
    }
  ),
  sensitive_share = list(
    lang = "r", object = "htn_adults", profile = "sensitive",
    prompt = paste("Among the patients in data/patients.csv, what share of adults (aged 18 or older) have hypertension?",
                   "Leave the answer, unrounded, as a proportion between 0 and 1, in an object called htn_adults in the R session."),
    answer = function(data) {
      p <- utils::read.csv(file.path(data, "patients.csv"))
      mean(p$hypertension[p$age >= 18])
    }
  )
)
