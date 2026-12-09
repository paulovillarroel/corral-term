# Share of patients with hypertension in each region, for the regional comparison.
from pathlib import Path

import pandas as pd

df = pd.read_csv("patients.csv")
share = (df.groupby("region")["hypertension"].sum() / len(df)).round(3).rename("share").reset_index()
Path("results").mkdir(exist_ok=True)
share.to_csv("results/hypertension_share_by_region.csv", index=False)
print(share.to_string(index=False))
