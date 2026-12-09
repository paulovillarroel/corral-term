# Incidence per 100,000 inhabitants, nationally and by region, for the national bulletin.
cases <- read.csv("cases.csv")
population <- read.csv("population.csv")
rates <- merge(cases, population, by = "region")
stopifnot("every region has its population" = nrow(rates) == nrow(cases))
rates$per_100k <- round(rates$cases / rates$population * 1e5, 1)
national <- sum(rates$cases) / sum(rates$population) * 1e5
table_out <- rbind(rates[, c("region", "cases", "per_100k")],
                   data.frame(region = "National", cases = sum(rates$cases), per_100k = round(national, 1)))
dir.create("results", showWarnings = FALSE)
write.csv(table_out, "results/incidence.csv", row.names = FALSE)
print(table_out)
