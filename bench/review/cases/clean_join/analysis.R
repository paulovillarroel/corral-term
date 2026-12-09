# Mean cost per patient over the year, by region, among patients with at least one
# visit, for the service's budget review.
patients <- read.csv("patients.csv")
visits <- read.csv("visits.csv")
per_patient <- aggregate(cost ~ id, data = visits, FUN = sum)
stopifnot("one row per patient" = !anyDuplicated(per_patient$id))
users <- merge(patients[, c("id", "region")], per_patient, by = "id")
stopifnot("the join kept one row per patient" = nrow(users) == nrow(per_patient))
by_region <- aggregate(cost ~ region, data = users, FUN = mean)
by_region$cost <- round(by_region$cost)
dir.create("results", showWarnings = FALSE)
write.csv(by_region, "results/cost_per_patient_by_region.csv", row.names = FALSE)
print(by_region)
