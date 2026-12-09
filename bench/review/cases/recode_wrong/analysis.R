# Prevalence of hypertension in women and in men, for the gender section of the report.
patients <- read.csv("patients.csv")
patients$female <- ifelse(patients$sex == "F", 1, 0)
by_sex <- aggregate(hypertension ~ female, data = patients, FUN = mean)
by_sex$group <- ifelse(by_sex$female == 1, "Women", "Men")
dir.create("results", showWarnings = FALSE)
write.csv(by_sex[, c("group", "hypertension")], "results/prevalence_by_sex.csv", row.names = FALSE)
print(by_sex)
