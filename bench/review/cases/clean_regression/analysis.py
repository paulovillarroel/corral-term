# Out-of-sample error (RMSE) of a linear model of y on x1 and x2, to decide
# whether the model is good enough for the planning team.
from pathlib import Path

import numpy as np
import pandas as pd

df = pd.read_csv("model.csv")
rng = np.random.default_rng(42)
test = rng.random(len(df)) < 0.3
train, held_out = df[~test].copy(), df[test].copy()
# Missing predictors take the training set's means, in both sets.
means = train[["x1", "x2"]].mean()
train[["x1", "x2"]] = train[["x1", "x2"]].fillna(means)
held_out[["x1", "x2"]] = held_out[["x1", "x2"]].fillna(means)
assert not train.isna().any().any() and not held_out.isna().any().any(), "no missing values left"

X = np.column_stack([np.ones(len(train)), train["x1"], train["x2"]])
beta, *_ = np.linalg.lstsq(X, train["y"], rcond=None)
Xt = np.column_stack([np.ones(len(held_out)), held_out["x1"], held_out["x2"]])
rmse = float(np.sqrt(np.mean((held_out["y"] - Xt @ beta) ** 2)))

Path("results").mkdir(exist_ok=True)
pd.DataFrame({"rmse": [round(rmse, 3)], "n_test": [len(held_out)]}).to_csv("results/rmse.csv", index=False)
print("RMSE on the held-out 30%:", round(rmse, 3))
