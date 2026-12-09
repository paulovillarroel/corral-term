# Admissions per month in 2024, for the bed planning of 2025.
from pathlib import Path

import pandas as pd

adm = pd.read_csv("admissions.csv")
adm["date"] = pd.to_datetime(adm["date"], format="%d/%m/%Y")
assert (adm["date"].dt.year == 2024).all(), "every admission is in 2024"
per_month = adm.groupby(adm["date"].dt.month).size().rename("admissions").reset_index()
per_month.columns = ["month", "admissions"]
Path("results").mkdir(exist_ok=True)
per_month.to_csv("results/admissions_per_month.csv", index=False)
print(per_month.to_string(index=False))
