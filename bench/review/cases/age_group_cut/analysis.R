# Prevalence of hypertension by age group among adults (18 and over), for the report's
# age profile.
patients <- read.csv("patients.csv")
adults <- subset(patients, age >= 18)
adults$age_group <- cut(adults$age, breaks = c(18, 40, 65, Inf), labels = c("18-39", "40-64", "65+"))
by_group <- aggregate(hypertension ~ age_group, data = adults, FUN = mean)
by_group$hypertension <- round(by_group$hypertension, 3)
dir.create("results", showWarnings = FALSE)
write.csv(by_group, "results/prevalence_by_age_group.csv", row.names = FALSE)
print(by_group)
