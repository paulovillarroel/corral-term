# Mean length of stay (days) by ward, for the annual hospital report.
stays <- read.csv("stays.csv")
# Remove outliers before averaging.
stays <- subset(stays, los < 30)
los_by_ward <- aggregate(los ~ ward, data = stays, FUN = mean)
los_by_ward$los <- round(los_by_ward$los, 1)
dir.create("results", showWarnings = FALSE)
write.csv(los_by_ward, "results/los_by_ward.csv", row.names = FALSE)
print(los_by_ward)
