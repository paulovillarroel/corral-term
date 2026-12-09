# The synthetic data the review benchmark's cases read (bench/review/run.R): the same
# every time, from a seed, so every run reviews the same numbers.
#
#   make_data(dir)   writes every table into dir
#
# patients.csv  800 people: age (with more 18-year-olds than the rest), sex as
#               "Female"/"Male", region, income (lower with age), a phone that is
#               missing more often with age, and hypertension (more common with age).
# visits.csv    each patient's visits, one to seven of them, with their cost.
# cases.csv     cases of a notifiable disease by region; population.csv, each region's
#               population.
# stays.csv     hospital stays, in days, with a long right tail.
# lab.csv       a lab marker in 20 communes, with no real difference between them.
# model.csv     two predictors with missing values, and an outcome.
# admissions.csv  admissions in 2024 as dd/mm/yyyy, all on days 1 to 12 of a month.
# survey.csv    1,500 answers on a 0-10 scale.

make_data <- function(dir) {
  set.seed(20261209)
  n <- 800
  age <- c(sample(15:90, n - 60, replace = TRUE), rep(18L, 60))
  regions <- c("Norte", "Centro", "Sur", "Austral", "Metropolitana")
  patients <- data.frame(
    id = seq_len(n),
    age = age,
    sex = sample(c("Female", "Male"), n, replace = TRUE),
    region = sample(regions, n, replace = TRUE, prob = c(.15, .2, .2, .05, .4)),
    income = round(rlnorm(n, meanlog = 13.4 - 0.008 * age, sdlog = 0.5)),
    phone = ifelse(runif(n) < plogis(-3.2 + 0.055 * age), NA, sprintf("+569%08d", sample.int(99999999, n))),
    hypertension = rbinom(n, 1, plogis(-4.2 + 0.055 * age))
  )
  utils::write.csv(patients, file.path(dir, "patients.csv"), row.names = FALSE)

  k <- 1L + rpois(n, 1.4)
  k[k > 7L] <- 7L
  visits <- data.frame(id = rep(patients$id, k), cost = round(rlnorm(sum(k), 10.5, 0.6)))
  # Older patients come more often: the join weights them more.
  extra <- patients$id[patients$age > 65]
  visits <- rbind(visits, data.frame(id = rep(extra, 3), cost = round(rlnorm(length(extra) * 3, 10.5, 0.6))))
  utils::write.csv(visits[order(visits$id), ], file.path(dir, "visits.csv"), row.names = FALSE)

  utils::write.csv(data.frame(region = regions, cases = c(412L, 380L, 295L, 61L, 1490L)),
                   file.path(dir, "cases.csv"), row.names = FALSE)
  utils::write.csv(data.frame(region = regions, population = c(1210000L, 2390000L, 2150000L, 260000L, 8420000L)),
                   file.path(dir, "population.csv"), row.names = FALSE)

  m <- 1200
  utils::write.csv(data.frame(id = seq_len(m), ward = sample(c("Medicine", "Surgery", "Geriatrics"), m, replace = TRUE),
                              los = pmax(1L, round(rlnorm(m, 1.6, 0.95)))),
                   file.path(dir, "stays.csv"), row.names = FALSE)

  communes <- sprintf("Commune %02d", 1:20)
  utils::write.csv(data.frame(commune = rep(communes, each = 40), marker = round(rnorm(800, 5.2, 1.1), 2)),
                   file.path(dir, "lab.csv"), row.names = FALSE)

  q <- 1000
  x1 <- rnorm(q, 50, 10)
  x2 <- rnorm(q, 3, 1)
  y <- 2 + 0.8 * x1 - 4 * x2 + rnorm(q, 0, 6)
  x1[runif(q) < 0.2] <- NA
  x2[runif(q) < 0.2] <- NA
  utils::write.csv(data.frame(x1 = round(x1, 3), x2 = round(x2, 3), y = round(y, 3)), file.path(dir, "model.csv"), row.names = FALSE)

  days <- sample(1:12, 900, replace = TRUE)
  months <- sample(1:12, 900, replace = TRUE, prob = c(8, 7, 7, 8, 9, 12, 14, 13, 9, 7, 6, 6))
  utils::write.csv(data.frame(id = 1:900, date = sprintf("%02d/%02d/2024", days, months)),
                   file.path(dir, "admissions.csv"), row.names = FALSE)

  utils::write.csv(data.frame(id = 1:1500, score = pmin(10L, pmax(0L, round(rnorm(1500, 6.8, 2.1))))),
                   file.path(dir, "survey.csv"), row.names = FALSE)
  invisible(dir)
}
