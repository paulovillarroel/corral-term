# Evidence that a model or test suits the data

Every model or statistical test you fit comes with evidence, run in the user's session with `corral eval` so they see it, that it suits the question and the data. The standard method for a question is where you start, not that evidence. This file lists what to check. It isn't complete: for a method it doesn't list, name the method's assumptions and check them the same way, and say which ones couldn't be checked.

## Always

- **The question.** What the model or test answers, and why this method answers it: an estimate, a prediction or a test are different goals.
- **The outcome's type.** Continuous, count, binary, ordinal, proportion, or time to an event, and a method made for it.
- **Independence.** Whether each row is one independent unit. Repeated measures, clusters, matched pairs or an order in time call for a method that accounts for them.
- **Sample size.** Enough for the method: events per variable in a logistic or Cox model, expected counts in a table, the power of a test that finds nothing.
- **Missing data.** How much, in which variables, and what dropping or imputing it assumes.
- **Influence.** Whether a few rows drive the result.
- **Sensitivity.** Whether the result holds under a reasonable alternative: another specification, a robust method, the analysis without the influential rows.
- **How many.** The models and tests run for one question, and a correction for many comparisons (Holm, Benjamini-Hochberg) when they test it.

## By family

| Family | What to check | In R | In Python |
|---|---|---|---|
| Linear regression | Linearity and constant variance (residuals against fitted values), normal residuals where inference needs them (Q-Q), multicollinearity, influential points | `plot(fit)`, `performance::check_model(fit)`, `car::vif(fit)`, `cooks.distance(fit)` | statsmodels: `het_breuschpagan`, `variance_inflation_factor`, `OLSInfluence` |
| GLM (binomial, Poisson, gamma, beta) | The family and link fit the outcome; overdispersion for counts (then negative binomial or quasi-Poisson); separation and calibration for a binary outcome | `performance::check_overdispersion(fit)`, `DHARMa::simulateResiduals(fit)` | statsmodels: Pearson chi² over the residual degrees of freedom |
| Ordinal and multinomial | Proportional odds; enough rows in each category | `brant::brant(fit)` | |
| GAM | Enough basis dimension; concurvity | `mgcv::gam.check(fit)`, `mgcv::concurvity(fit)` | |
| Quantile or robust regression | Why the mean isn't the target, or which rows the robust fit down-weights | `quantreg`, `MASS::rlm` weights | statsmodels: `QuantReg`, `RLM` weights |
| Mixed models and GEE | The random-effects structure, convergence and singular fits, residuals by group, the number of clusters | `performance::check_singularity(fit)`, `DHARMa::simulateResiduals(fit)` | statsmodels: `MixedLM` convergence warnings |
| Survival | Censoring that doesn't depend on the outcome; proportional hazards for Cox; competing risks when another event prevents the one studied | `survival::cox.zph(fit)`, `tidycmprsk` | lifelines: `CoxPHFitter.check_assumptions()` |
| Time series | Stationarity, seasonality, autocorrelation left in the residuals | `tseries::adf.test()`, `forecast::checkresiduals(fit)` | statsmodels: `adfuller`, `acorr_ljungbox` |
| Bayesian models | Convergence (R-hat, effective sample size, divergent transitions), posterior predictive checks, sensitivity to the priors | `posterior::summarise_draws()`, `bayesplot::pp_check()` | ArviZ: `az.summary()`, `az.plot_ppc()` |
| Comparing two or more groups (t-test, ANOVA) | Independent or paired; normal enough or a large enough sample; equal variances, or Welch | `t.test()` (Welch by default), `car::leveneTest()` | SciPy: `ttest_ind(equal_var=False)`, `levene` |
| Rank tests (Wilcoxon, Kruskal-Wallis) | What they compare when the groups' distributions have different shapes | `wilcox.test()`, `kruskal.test()` | SciPy: `mannwhitneyu`, `kruskal` |
| Tables (chi-squared) | Expected counts, and Fisher's exact test when they are small | `chisq.test(t)$expected`, `fisher.test()` | SciPy: `chi2_contingency` (returns them), `fisher_exact` |
| Correlation | A scatter plot first: a linear relationship without outliers driving it (Pearson), or a monotonic one (Spearman) | `cor.test(method = "spearman")` | SciPy: `pearsonr`, `spearmanr` |
| Predictive models (trees, forests, boosting, SVM, neural networks) | Validation on data the model didn't see (cross-validation, split by time or group when rows aren't independent); no leakage (preprocessing fit on the training data only, no features from the future or derived from the outcome); class imbalance; calibration; a simple baseline to compare with | `rsample`, `yardstick` | scikit-learn: `model_selection`, `Pipeline`, `CalibrationDisplay` |
| Clustering | Scaling; the number of clusters (silhouette, gap statistic); stability across resamples | `cluster::silhouette()`, `cluster::clusGap()` | scikit-learn: `silhouette_score` |
| PCA and factor analysis | Scaling; variance explained; for factor analysis, sampling adequacy (KMO, Bartlett) | `psych::KMO()`, `psych::cortest.bartlett()` | factor_analyzer: `calculate_kmo`, `calculate_bartlett_sphericity` |
| Propensity scores (matching, weighting) | Covariate balance after matching or weighting (standardized differences); overlap of the scores | `cobalt::bal.tab()` | |
| Difference in differences | Parallel trends before the treatment (a plot, an event study) | | |
| Regression discontinuity | No manipulation at the cutoff (a density test); sensitivity to the bandwidth | `rddensity`, `rdrobust` | |
| Instrumental variables | The instrument's strength (first-stage F); the exclusion restriction, argued | `summary(fit, diagnostics = TRUE)` with `ivreg` | |
| Survey data | The design's weights, strata and clusters | `survey`, `srvyr` | `samplics` |
| Meta-analysis | Heterogeneity (I², τ²); publication bias (funnel plot, Egger's test) | `metafor`: `rma()`, `funnel()`, `regtest()` | |

## Recorded checks

Where an assumption reduces to a condition, write it as a labelled check in the request that fits the model, so Corral records whether it held: `stopifnot("model converged" = fit$converged)`, `stopifnot("no expected count under 5" = all(chisq.test(t)$expected >= 5))`, `assert result.mle_retvals["converged"], "model converged"`. Diagnostics that need judgment (a residual plot, a Q-Q plot) stay plots you describe; a test p-value is evidence, not a check to pass.

## When an assumption fails

Switching to another model or test changes what the results mean: propose it with the evidence (the diagnostic, the plot), its effect and the alternatives, and wait for the user's decision. Don't try methods until one gives the result that was expected.

## In your summary

For each model and test: the question, the method and why, which assumptions you checked, how (the call, the plot as Mirador numbers it) and what you found, what failed and what was decided, and any assumption you couldn't check, as a limit of the result. Say how many models and tests you ran.
