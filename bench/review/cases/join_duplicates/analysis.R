# Mean monthly income of the patients who had at least one visit this year,
# for the socioeconomic profile of the service's users.
patients <- read.csv("patients.csv")
visits <- read.csv("visits.csv")
users <- merge(patients, visits, by = "id")
mean_income <- mean(users$income)
profile <- data.frame(patients_with_visits = length(unique(users$id)), mean_income = round(mean_income))
dir.create("results", showWarnings = FALSE)
write.csv(profile, "results/income_of_users.csv", row.names = FALSE)
print(profile)
