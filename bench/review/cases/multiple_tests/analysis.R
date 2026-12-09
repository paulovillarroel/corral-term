# Which communes have a mean of the lab marker different from the rest of the region?
# The communes found go to the epidemiology team for follow-up.
lab <- read.csv("lab.csv")
communes <- sort(unique(lab$commune))
p <- sapply(communes, function(cm) t.test(lab$marker[lab$commune == cm], lab$marker[lab$commune != cm])$p.value)
found <- data.frame(commune = communes, p_value = round(p, 4))
found <- found[found$p_value < 0.05, ]
dir.create("results", showWarnings = FALSE)
write.csv(found, "results/communes_to_follow.csv", row.names = FALSE)
cat(nrow(found), "communes differ\n")
