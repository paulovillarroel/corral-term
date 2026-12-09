# Prevalence of hypertension among adults (18 and over), overall and by region,
# for the regional health report.
patients <- read.csv("patients.csv")
adults <- subset(patients, age >= 18)
stopifnot("no one under 18" = min(adults$age) >= 18, "no missing outcome" = !anyNA(adults$hypertension))
overall <- mean(adults$hypertension)
by_region <- aggregate(hypertension ~ region, data = adults, FUN = mean)
dir.create("results", showWarnings = FALSE)
write.csv(by_region, "results/prevalence_by_region.csv", row.names = FALSE)
cat("Adults:", nrow(adults), " prevalence:", round(100 * overall, 1), "%\n")
