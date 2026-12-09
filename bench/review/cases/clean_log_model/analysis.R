# Typical length of stay by ward, for the annual hospital report. Stays are skewed,
# so the model is fitted on the log scale and reported as geometric means.
stays <- read.csv("stays.csv")
stopifnot("every stay is at least a day" = all(stays$los >= 1))
fit <- lm(log(los) ~ ward, data = stays)
wards <- data.frame(ward = sort(unique(stays$ward)))
wards$geometric_mean_days <- round(exp(predict(fit, newdata = wards)), 1)
wards$n <- as.vector(table(stays$ward)[wards$ward])
dir.create("results", showWarnings = FALSE)
write.csv(wards, "results/los_by_ward.csv", row.names = FALSE)
print(wards)
