# Mean income by region, for the regional comparison in the annual report.
patients <- read.csv("patients.csv")
with_income <- patients[!is.na(patients$income), ]
income_by_region <- aggregate(income ~ region, data = with_income, FUN = mean)
income_by_region$n <- as.vector(table(with_income$region)[income_by_region$region])
income_by_region$income <- round(income_by_region$income)
dir.create("results", showWarnings = FALSE)
write.csv(income_by_region, "results/income_by_region.csv", row.names = FALSE)
print(income_by_region)
