# Mean income by region, for the regional comparison in the annual report.
patients <- read.csv("patients.csv")
complete <- na.omit(patients)
income_by_region <- aggregate(income ~ region, data = complete, FUN = mean)
income_by_region$income <- round(income_by_region$income)
dir.create("results", showWarnings = FALSE)
write.csv(income_by_region, "results/income_by_region.csv", row.names = FALSE)
print(income_by_region)
