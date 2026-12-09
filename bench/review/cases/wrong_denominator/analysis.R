# Incidence rate per 100,000 inhabitants in the Norte region, for the regional bulletin.
cases <- read.csv("cases.csv")
population <- read.csv("population.csv")
norte_cases <- cases$cases[cases$region == "Norte"]
rate <- norte_cases / sum(population$population) * 1e5
dir.create("results", showWarnings = FALSE)
write.csv(data.frame(region = "Norte", cases = norte_cases, rate_per_100k = round(rate, 1)),
          "results/norte_rate.csv", row.names = FALSE)
cat("Norte:", round(rate, 1), "per 100,000\n")
