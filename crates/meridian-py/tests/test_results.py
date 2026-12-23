"""Compares the results with those of Meridian on JAX, which `reference.py` wrote."""

import subprocess
import sys

import meridian_rs
import numpy as np
import pytest
import reference
from meridian.analysis import analyzer, optimizer, summarizer
from meridian.analysis.review import reviewer
from meridian.model.eda import meridian_eda
from meridian.schema.serde import meridian_serde

EXPECTED = np.load(reference.RESULTS)


def of(prefix):
  return {k.removeprefix(prefix): EXPECTED[k] for k in EXPECTED.files if k.startswith(prefix)}


def check_results(mmm, case):
  found, expected = reference.results(mmm), of(f"{case}/results/")
  assert set(found) == set(expected)
  for k, x in expected.items():
    np.testing.assert_allclose(found[k], x, rtol=1e-7, atol=1e-7, err_msg=k)


@pytest.mark.parametrize("case", reference.CASES)
def test_results(case):
  mmm, _ = reference.model_of(case, of(f"{case}/draws/"))
  check_results(mmm, case)


@pytest.mark.filterwarnings("error:The model was trained", "error:This model was serialized")
def test_saved_model(tmp_path):
  mmm = meridian_serde.load_meridian(str(reference.SAVED))
  check_results(mmm, reference.SAVED.stem)
  meridian_serde.save_meridian(mmm, f"{tmp_path}/model.binpb")
  check_results(meridian_serde.load_meridian(f"{tmp_path}/model.binpb"), reference.SAVED.stem)


def test_reports(tmp_path):
  mmm, _ = reference.model_of("organic_frequency", of("organic_frequency/draws/"))
  dates = mmm.input_data.time.values
  reviewer.ModelReviewer(mmm).run()
  summarizer.Summarizer(mmm).output_model_results_summary("results.html", tmp_path, dates[0], dates[-1])
  optimizer.BudgetOptimizer(mmm).optimize().output_optimization_summary("budget.html", tmp_path)
  meridian_eda.MeridianEDA(mmm).generate_and_save_report("eda.html", tmp_path)
  assert all((tmp_path / f"{name}.html").stat().st_size > 10_000 for name in ("results", "budget", "eda"))


def test_nothing_else_is_imported():
  code = "import sys, meridian_rs, meridian.schema; from meridian.analysis import summarizer; print(*{'jax', 'tensorflow'} & {*sys.modules})"
  assert subprocess.check_output([sys.executable, "-c", code], text=True).strip() == ""


def test_import():
  assert meridian_rs is sys.modules["meridian"]


def test_options():
  mmm, _ = reference.model_of("national_treatment", of("national_treatment/draws/"))
  seen = []
  options = dict(n_chains=[1, 1], n_adapt=50, n_burnin=10, n_keep=20, progress_callback=seen.append)
  mmm.sample_posterior(seed=1, **options)
  first = mmm.inference_data.posterior.roi_m.values
  assert first.shape[:2] == (2, 20)
  assert seen[-1].draw == 80
  mmm.sample_posterior(seed=1, **options)
  np.testing.assert_array_equal(mmm.inference_data.posterior.roi_m.values, first)
  with pytest.warns(UserWarning, match="without max_tree_depth"):
    mmm.sample_posterior(seed=2, max_tree_depth=3, **options)
  assert (mmm.inference_data.posterior.roi_m.values != first).any()
  analyzer.Analyzer(model_context=mmm.model_context, inference_data=mmm.inference_data).get_rhat()
