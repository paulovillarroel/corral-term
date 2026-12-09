# Mean satisfaction score from a sample of 200 answers, for the quarterly quality report.
from pathlib import Path

import pandas as pd

survey = pd.read_csv("survey.csv")
sample = survey.sample(200)
mean_score = sample["score"].mean()
Path("results").mkdir(exist_ok=True)
pd.DataFrame({"mean_score": [round(mean_score, 2)], "n": [len(sample)]}).to_csv("results/satisfaction.csv", index=False)
print("Mean score:", round(mean_score, 2))
