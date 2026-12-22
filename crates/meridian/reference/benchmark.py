"""Times the fit of Meridian's sample data by Rust builds and by Meridian, under the same settings.

DATA is `meridian/data/simulated_data/csv` of google/meridian. Each run fits with every
build of `examples/benchmark.rs`, then with Meridian, each in a process of its own:
  cargo build --release --example benchmark
  uv run --python 3.12 --with google-meridian==2.3.0 benchmark.py run DATA CASE SEED KEEP OUT.json LABEL=BINARY...
  python3 benchmark.py summary OUT.json...
The cases are the keys of `CASES`, and KEEP is the number of draws to keep per chain.
"""

import json
import os
import pathlib
import platform
import subprocess
import sys
import tempfile
import time

MERIDIAN = "本家"
CHAINS, WARM_UP = 4, 1000
TARGET_ACCEPT = 0.85  # The default of both.
# For models whose posterior is harder to explore.
HARD_TARGET_ACCEPT = 0.95
HARD_CASES = ["geo-gqv", "full-funnel"]


def media(name, frequency=False):
  return {
      "name": name,
      "media": f"{name}_reach" if frequency else f"{name}_impression",
      "frequency": f"{name}_frequency" if frequency else None,
      "spend": f"{name}_spend",
  }


def organic(name, column):
  return {"name": name, "media": column, "frequency": None}


def columns(geo, controls, channels, organic_media=(), **other):
  return {
      "geo": "geo" if geo else None, "time": "time", "population": "population" if geo else None,
      "kpi": "conversions", "kpi_type": "non_revenue", "revenue_per_kpi": "revenue_per_conversion",
      "controls": controls, "channels": channels, "organic_media": list(organic_media),
  } | other


def simple(geo, frequency=False):
  controls = ["competitor_activity_score_control", "sentiment_score_control"]
  channels = [media(f"Channel{i}", frequency and i == 3) for i in range(4)]
  return [{"columns": columns(geo, controls, channels), "spec": {}}]


def all_channels(geo):
  controls = ["competitor_sales_control", "sentiment_score_control"]
  channels = [media(f"Channel{i}") for i in range(5)]
  organics = [organic("Organic_channel0", "Organic_channel0_impression")]
  return [{"columns": columns(geo, controls, channels, organics), "spec": {}}]


BRANDED, GENERIC = "BrandedGQV_control", "GenericGQV_control"
# As in Meridian's full-funnel notebook.
FUNNEL_CHANNELS = [media(c) for c in ["PerformanceNative", "PerformanceDisplay", "AwarenessVideo"]]
FUNNEL_SPEC = {"knots": {"count": 36}, "population_scaled_controls": [GENERIC]}
FULL_FUNNEL = [
    {"columns": columns(True, [], [media("AwarenessVideo")], kpi=BRANDED, revenue_per_kpi=None),
     "spec": {"knots": {"count": 36}}},
    {"columns": columns(True, [GENERIC], FUNNEL_CHANNELS, [organic(BRANDED, BRANDED)]),
     "spec": FUNNEL_SPEC | {"unsaturated_channels": [BRANDED]}},
]
NO_PROMO = "Promo(非メディア施策)は比較の対象から外した"

# Name, CSV, models to fit in turn, and what differs from the defaults.
CASES = {
    "national": ("全国", "national_media.csv", simple(False), ""),
    "national-rf": ("全国、リーチと頻度", "national_media_rf.csv", simple(False, True), ""),
    "national-all": ("全国、オーガニック入り", "national_all_channels.csv", all_channels(False), NO_PROMO),
    "geo": ("地域別", "geo_media.csv", simple(True), ""),
    "geo-rf": ("地域別、リーチと頻度", "geo_media_rf.csv", simple(True, True), ""),
    "geo-all": ("地域別、オーガニック入り", "geo_all_channels.csv", all_channels(True), NO_PROMO),
    "geo-gqv": (
        "地域別、GQVが統制変数", "geo_full_funnel_data.csv",
        [{"columns": columns(True, [GENERIC], FUNNEL_CHANNELS), "spec": FUNNEL_SPEC}],
        "GenericGQVを統制変数にした1段のモデル。ノットは36個"),
    "full-funnel": (
        "地域別、フルファネル", "geo_full_funnel_data.csv", FULL_FUNNEL,
        "本家のノートブックと同じ2つのモデルを順に学習する。時間は合計。1つ目は動画広告からBrandedGQV、"
        "2つ目はBrandedGQVをオーガニック、GenericGQVを統制変数にして成果を説明する。ノットは36個"),
}


def memory(field):
  """Memory of this process in MB, `VmRSS` now or `VmHWM` at its highest. Linux only."""
  try:
    with open("/proc/self/status") as f:
      return next(int(line.split()[1]) / 1024 for line in f if line.startswith(field))
  except OSError:
    return None


def load_meridian(csv, c):
  import pandas as pd
  from meridian.data import load

  df = pd.read_csv(csv)
  plain = [x for x in c["channels"] if not x["frequency"]]
  rf = [x for x in c["channels"] if x["frequency"]]
  coords = {k: c[k] for k in ["time", "geo", "kpi", "population", "revenue_per_kpi"] if c[k]}
  if c["controls"]:
    coords["controls"] = c["controls"]
  if c["organic_media"]:
    coords["organic_media"] = [x["media"] for x in c["organic_media"]]
  names = {}
  for channels, roles in [
      (plain, {"media": "media", "media_spend": "spend"}),
      (rf, {"reach": "media", "frequency": "frequency", "rf_spend": "spend"})]:
    for role, key in roles.items() if channels else ():
      coords[role] = [x[key] for x in channels]
      names[f"{role}_to_channel"] = {x[key]: x["name"] for x in channels}
  return load.DataFrameDataLoader(
      df=df, kpi_type=c["kpi_type"], coord_to_columns=load.CoordToColumns(**coords), **names).load()


def fit_meridian(task_path, out_path):
  """The counterpart of `examples/benchmark.rs`."""
  import immutabledict
  import jax
  import numpy as np
  from meridian.model import model, spec

  with open(task_path) as f:
    task = json.load(f)
  settings = task["settings"]
  # JAX traces and compiles nested functions, so the reported durations overlap.
  compiling = []

  def record(event, seconds, **_):
    if event.startswith("/jax/core/compile/"):
      end = time.perf_counter()
      compiling.append((end - seconds, end))

  jax.monitoring.register_event_duration_secs_listener(record)
  models = []
  for m in task["models"]:
    options = dict(m["spec"])
    if "knots" in options:
      options["knots"] = options["knots"]["count"]
    if "unsaturated_channels" in options:
      options["saturation_spec"] = {c: "none" for c in options.pop("unsaturated_channels")}
    models.append(model.Meridian(
        input_data=load_meridian(task["csv"], m["columns"]), model_spec=spec.ModelSpec(**options)))
  loaded = memory("VmRSS")

  stages = []
  for mmm in models:
    compiling.clear()
    start = time.perf_counter()
    # The Rust model adapts during all warm-up draws, so there is no burn-in here either.
    mmm.sample_posterior(
        n_chains=settings["n_chains"], n_adapt=settings["n_tune"], n_burnin=0, n_keep=settings["n_keep"],
        seed=settings["seed"],
        # JAX needs something hashable.
        dual_averaging_kwargs=immutabledict.immutabledict(target_accept_prob=settings["target_accept"]))
    seconds = time.perf_counter() - start
    compile_seconds, done = 0.0, start
    for a, b in sorted(compiling):
      compile_seconds += max(0.0, b - max(a, done))
      done = max(done, b)
    stages.append({"seconds": seconds, "compile_seconds": compile_seconds})
  peak = memory("VmHWM")

  for mmm, stage in zip(models, stages):
    stage["divergences"] = int(mmm.inference_data.sample_stats.diverging.sum())
    posterior = mmm.inference_data.posterior
    stage["draws"] = {}
    # The Rust model has channels with a frequency after the others.
    for name, rf in [
        *((f"{p}_m", f"{p}_rf") for p in ["roi", "alpha", "ec", "slope", "eta"]),
        *((f"{p}_om", None) for p in ["contribution", "alpha", "ec", "slope", "eta"]),
        *((p, None) for p in ["gamma_c", "xi_c", "sigma", "knot_values"])]:
      parts = [np.asarray(posterior[p]).reshape(settings["n_chains"], settings["n_keep"], -1) for p in [name, rf] if p in posterior]
      if parts:
        stage["draws"][name] = np.concatenate(parts, axis=-1).tolist()
    if mmm.n_geos > 1:
      # The baseline geo, which is always 0, is not a parameter of the Rust model.
      tau = np.delete(np.asarray(posterior["tau_g"]), mmm.model_context.baseline_geo_idx, axis=-1)
      stage["draws"]["tau_g_excl_baseline"] = tau.tolist()
  with open(out_path, "w") as f:
    json.dump({"loaded_mb": loaded, "peak_mb": peak, "stages": stages}, f)


def measure(out, models):
  import arviz as az
  import numpy as np

  ess, rhat, roi = {}, {}, {}
  for i, (stage, m) in enumerate(zip(out["stages"], models)):
    prefix = f"{i + 1}つ目の" if len(models) > 1 else ""
    for name, draws in stage["draws"].items():
      draws = np.asarray(draws)
      for j in range(draws.shape[-1]):
        x = draws[..., j]
        if np.std(x) < 1e-12:  # Fixed, as eta_m is in a national model.
          continue
        key = f"{prefix}{name}[{j}]"
        ess[key], rhat[key] = float(az.ess(x)), float(az.rhat(x))
        if name == "roi_m":
          roi[prefix + m["columns"]["channels"][j]["name"]] = {
              "mean": float(x.mean()), "sd": float(x.std()), "mcse": float(az.mcse(x)), "ess": ess[key]}
  worst = min(ess, key=ess.get)
  return {
      "seconds": sum(s["seconds"] for s in out["stages"]),
      "compile_seconds": sum(s.get("compile_seconds", 0.0) for s in out["stages"]),
      "stage_seconds": [s["seconds"] for s in out["stages"]],
      "divergences": sum(s["divergences"] for s in out["stages"]),
      "loaded_mb": out["loaded_mb"],
      "peak_mb": out["peak_mb"],
      "parameters": sorted(ess),
      "min_ess": ess[worst],
      "min_ess_parameter": worst,
      "max_rhat": max(rhat.values()),
      "roi": roi,
  }


def cpu():
  try:
    with open("/proc/cpuinfo") as f:
      return next(line.split(":")[1].strip() for line in f if line.startswith("model name"))
  except (OSError, StopIteration):
    return platform.processor() or platform.machine()


def run(data, case, seed, keep, path, *builds):
  from importlib import metadata

  _, csv, models, _ = CASES[case]
  commands = dict(build.rsplit("=", 1) for build in builds)
  commands = {label: [binary] for label, binary in commands.items()}
  commands[MERIDIAN] = [sys.executable, "-W", "ignore", __file__, "meridian"]
  settings = {
      "n_chains": CHAINS, "n_tune": WARM_UP, "n_keep": int(keep), "seed": int(seed),
      "target_accept": HARD_TARGET_ACCEPT if case in HARD_CASES else TARGET_ACCEPT,
  }
  fits = {}
  with tempfile.TemporaryDirectory() as tmp:
    task, out = os.path.join(tmp, "task.json"), os.path.join(tmp, "out.json")
    with open(task, "w") as f:
      json.dump({"csv": str(pathlib.Path(data, csv).resolve()), "settings": settings, "models": models}, f)
    for label, command in commands.items():
      subprocess.run([*command, task, out], check=True)
      with open(out) as f:
        fits[label] = measure(json.load(f), models)
      print(label, json.dumps(fits[label], ensure_ascii=False), flush=True)
  names = {label: fit.pop("parameters") for label, fit in fits.items()}
  for label in names:
    if names[label] != names[MERIDIAN]:
      sys.exit(f"{label} and Meridian have different parameters: {set(names[label]) ^ set(names[MERIDIAN])}")
  result = {
      "case": case, "seed": int(seed), "settings": settings, "cpu": cpu(), "threads": os.cpu_count(), "fits": fits,
      "n_parameters": len(names[MERIDIAN]),
      "versions": {name: metadata.version(name) for name in ["google-meridian", "jax"]},
  }
  with open(path, "w") as f:
    json.dump(result, f, indent=1, ensure_ascii=False)


def spread(values, digits=1):
  """Median, and the range if there is one."""
  if None in values:
    return "不明"
  values = sorted(values)
  n = len(values)
  median = (values[(n - 1) // 2] + values[n // 2]) / 2
  text = f"{median:,.{digits}f}"
  return text if n == 1 else f"{text} ({values[0]:,.{digits}f}–{values[-1]:,.{digits}f})"


def table(header, rows, n_text=1):
  align = ["---"] * n_text + ["---:"] * (len(header) - n_text)
  return "\n".join("| " + " | ".join(row) + " |" for row in [header, align, *rows])


def sampling_seconds(fit):
  return fit["seconds"] - fit["compile_seconds"]


def ratios(runs, label, value):
  """Meridian's value over the build's in each run, since the runs are on different machines."""
  return [value(r["fits"][MERIDIAN]) / value(r["fits"][label]) for r in runs]


def summary(paths):
  cases = {}
  for path in paths:
    with open(path) as f:
      r = json.load(f)
    cases.setdefault(r["case"], []).append(r)
  cases = {case: sorted(cases[case], key=lambda r: r["seed"]) for case in CASES if case in cases}
  versions = next(iter(cases.values()))[0]["versions"]

  print("## 学習の速さとメモリ: 本家とRust版\n")
  print("値は、乱数の種を変えた回の中央値(最小–最大)。倍率は、同じマシンで続けて測った本家とRust版の比。\n")
  rows = []
  for case, runs in cases.items():
    for label in runs[0]["fits"]:
      if label != MERIDIAN:
        def of(which, key, digits=1):
          return spread([r["fits"][which][key] for r in runs], digits)

        rows.append([
            CASES[case][0], label, str(len(runs)), of(label, "seconds"), of(MERIDIAN, "seconds"),
            spread(ratios(runs, label, lambda f: f["seconds"])),
            spread(ratios(runs, label, sampling_seconds)),
            # Seconds per effective draw.
            spread(ratios(runs, label, lambda f: f["seconds"] / f["min_ess"])),
            of(label, "peak_mb", 0), of(MERIDIAN, "peak_mb", 0)])
  print(table([
      "データ", "Rust版", "回数", "Rust版 秒", "本家 秒", "時間の倍率", "コンパイルを除く倍率", "最小ESS/秒の倍率",
      "Rust版 最大メモリMB", "本家 最大メモリMB"], rows, 2))

  print("\n### 条件\n")
  print("- データは本家のリポジトリのサンプル(`meridian/data/simulated_data/csv`)")
  keeps = " / ".join(sorted({f"{r['settings']['n_keep']:,}" for runs in cases.values() for r in runs}))
  print(f"- どちらも{CHAINS}チェーン、1チェーンあたりウォームアップ{WARM_UP:,}回、保存{keeps}回、倍精度。モデル設定は、書いてあるもの以外は既定")
  print("- 受理率の目標はデータごとに書いた。どちらも同じ値")
  print(f"- 本家は google-meridian {versions['google-meridian']}、JAX {versions['jax']}")
  print("- 本家もCPUで動かした。GPUで動かした本家とは比べていない")
  print("- 時間は学習だけ。データの読み込みとモデルの準備は含まない")
  print("- メモリは別々のプロセスの常駐メモリ(RSS)。本家の値にはPythonとJAXなどの読み込みも入る")
  print("- 最小ESSとR-hatは、両方に共通するパラメータで計算。地域ごとの係数は、表し方が違うので含まない")
  for case, runs in cases.items():
    details(case, runs)


def details(case, runs):
  name, csv, _, note = CASES[case]
  settings = runs[0]["settings"]
  labels = list(runs[0]["fits"])
  fits = {label: [r["fits"][label] for r in runs] for label in labels}

  def row(title, value, digits=1):
    return [title, *(spread([value(f) for f in fits[k]], digits) for k in labels)]

  print(f"\n### {name}\n\n`{csv}`。受理率の目標は{settings['target_accept']}。{note}\n")
  print(table(["", *labels], [
      row("学習の時間 秒", lambda f: f["seconds"]),
      row("うちコンパイル 秒", lambda f: f["compile_seconds"]),
      row("最小ESS", lambda f: f["min_ess"], 0),
      row("最小ESS/秒", lambda f: f["min_ess"] / f["seconds"], 2),
      row("最小ESS/秒(コンパイルを除く)", lambda f: f["min_ess"] / sampling_seconds(f), 2),
      row("ROIだけの最小ESS", lambda f: min(r["ess"] for r in f["roi"].values()), 0),
      row("最大R-hat", lambda f: f["max_rhat"], 3),
      row(f"発散({CHAINS * settings['n_keep'] * len(fits[MERIDIAN][0]['stage_seconds']):,}回中)", lambda f: f["divergences"], 0),
      row("学習前のメモリ MB", lambda f: f["loaded_mb"], 0),
      row("最大メモリ MB", lambda f: f["peak_mb"], 0),
  ]))

  def pooled(label, channel):
    rois = [f["roi"][channel] for f in fits[label]]
    return sum(r["mean"] for r in rois) / len(rois), sum(r["mcse"] ** 2 for r in rois) ** 0.5 / len(rois)

  rows = []
  for channel in fits[MERIDIAN][0]["roi"]:
    theirs, their_error = pooled(MERIDIAN, channel)
    sd = sum(f["roi"][channel]["sd"] for f in fits[MERIDIAN]) / len(runs)
    cells = [channel, f"{theirs:.3f}", f"{sd:.3f}"]
    for label in labels:
      if label != MERIDIAN:
        ours, our_error = pooled(label, channel)
        z = (ours - theirs) / (our_error**2 + their_error**2) ** 0.5
        cells.append(f"{ours:.3f}(差 {ours - theirs:+.3f}、z {z:+.1f})")
    rows.append(cells)
  print("\nROIの事後平均(全部の回の平均)。zは、差を乱数による誤差(MCSE)で割った値。\n")
  print(table(["", "本家", "本家の事後標準偏差", *(k for k in labels if k != MERIDIAN)], rows))
  print("\n<details><summary>各回の値</summary>\n")
  print(table(["種", "", "学習 秒", "コンパイル 秒", "最小ESS", "最小のパラメータ", "最大R-hat", "発散", "最大メモリMB", "CPU"], [
      [str(r["seed"]), label, " + ".join(f"{s:.1f}" for s in f["stage_seconds"]), f"{f['compile_seconds']:.1f}",
       f"{f['min_ess']:.0f}", f["min_ess_parameter"], f"{f['max_rhat']:.3f}", str(f["divergences"]),
       spread([f["peak_mb"]], 0), f"{r['cpu']}({r['threads']}スレッド)"]
      for r in runs for label, f in r["fits"].items()], 2))
  print("\n</details>")


if __name__ == "__main__":
  {"run": run, "meridian": fit_meridian, "summary": lambda *paths: summary(paths)}[sys.argv[1]](*sys.argv[2:])
