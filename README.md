<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/images/header-dark.svg">
  <img alt="meridian-rs: PCの中だけで動くマーケティング・ミックス・モデリング。Google MeridianをRustで書き直した、非公式の実装" src=".github/images/header-light.svg" width="100%">
</picture>

[![CI](https://github.com/hirakawat-hmp/meridian-rs/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/hirakawat-hmp/meridian-rs/actions/workflows/ci.yml)
[![最新リリース](https://img.shields.io/github/v/release/hirakawat-hmp/meridian-rs?label=release&color=1a1a1a)](https://github.com/hirakawat-hmp/meridian-rs/releases/latest)
[![対応OS](https://img.shields.io/badge/OS-macOS%20%7C%20Windows-1a1a1a)](https://github.com/hirakawat-hmp/meridian-rs/releases/latest)
[![ライセンス](https://img.shields.io/github/license/hirakawat-hmp/meridian-rs?color=1a1a1a)](LICENSE)

*An unofficial Rust rewrite of [Google Meridian](https://github.com/google/meridian) (marketing mix modeling) as a local MCP server. Reports and the dashboard are in Japanese.*

Claudeに頼むだけで、CSVの確認、学習、予算の最適化、レポート作成までを進められるMCPサーバーです。サーバーは外部と通信せず、CSVと学習したモデルはPCの中に置いたままにします。ただし、Claudeが読んだCSVの一部、集計、結果は、会話の一部としてClaudeに送られます。

個人が作っている非公式の実装です。Googleの公式版ではなく、Googleによる承認や支援も受けていません。

## できること

- **データの確認**: CSVの列の対応、外れ値、相関などを学習の前に調べる
- **学習**: 全国・地域別、リーチと頻度、オーガニックメディア、値引きや価格などの施策、フルファネルのモデルに対応する。広告の効果が途中の日付から変わるモデルや、一部のデータを外して精度を確かめる学習もできる
- **事前の知識の反映**: 地域実験やリフトテストの結果を、ROIの想定に変えて学習に使う
- **予算の最適化**: 総額を固定した配分と、目標ROIからの逆算。将来の計画の予測、一部の地域だけの配分、国別など複数のモデルで共有する予算にも対応する
- **レポート**: ネットにつながらなくても開けるHTMLと、文字や図形を編集できるPowerPointを、同じ内容で作る
- **Pythonへの書き出し**: 学習したモデルや学習前のデータを、本家のPython版がそのまま読める形式で書き出す。学習し直さずに、本家の分析や可視化を使える
- **Pythonから使う**: 本家を使う今のコードが、`import meridian_rs as meridian` を足すだけで、本家、JAX、TensorFlowをインストールせずに動く。学習はRustで速い
- **管理画面**: 学習の進み具合を見て、広告費をスライダーで動かして見込みを比べる

<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/images/report-dark.png">
  <img alt="広告費と増えた売上を、チャネルごとに90%区間つきで示したレポート" src=".github/images/report-light.png" width="100%">
</picture>

<p align="center"><sub>学習結果のレポート。本家のサンプルデータで作成</sub></p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/images/scenario-dark.png">
  <img alt="チャネルごとの広告費をスライダーで動かし、売上の見込みを比べる画面" src=".github/images/scenario-light.png" width="100%">
</picture>

<p align="center"><sub>シナリオプランナー。▲はおすすめの配分。本家のサンプルデータで作成</sub></p>

## はじめかた

[Releases](https://github.com/hirakawat-hmp/meridian-rs/releases/latest) から、使う場所に合うものをダウンロードします。どれもMac(Apple SiliconとIntel)とWindowsに対応します。

| 使う場所 | ファイル | 入れ方 |
|---|---|---|
| Claude Desktopのチャット | `meridian-mcp.mcpb` | 設定の「拡張機能」→「詳細設定」→「拡張機能をインストール…」 |
| Claude Code | `meridian-mcp-plugin.zip` | `claude --plugin-dir meridian-mcp-plugin.zip`。分析の進め方をまとめたスキルも入る |

Claude Desktopでは、次の4つのスキルも入れると、分析の進め方や結果の読み方までClaudeが案内します。

- `meridian-model-building.zip`: データの準備から学習まで
- `meridian-result-visualization.zip`: 結果の説明とレポート
- `meridian-budget-optimization.zip`: 予算の配分
- `meridian-doc-consultant.zip`: 本家の資料にもとづく質問への回答

サイドバーの「Plugins」→「Add」→「Upload plugin」から、ZIPのまま1つずつアップロードします。サイドバーが「Customize」の場合は、「Customize」→「Skills」→「+」→「+ Create skill」→「Upload a skill」です。設定の「Capabilities」で、コードの実行とファイルの作成を有効にしておく必要があります([公式の手順](https://support.claude.com/en/articles/12512180-use-skills-in-claude))。TeamとEnterpriseでは、管理者が組織の設定の「Plugins & skills」で有効にします。

入れたら、Claudeに「管理画面を開いて」「このCSVで広告の効果を分析して」のように頼みます。

> [!NOTE]
> 実行ファイルに署名がないため、OSに警告されたり、起動を止められたりすることがあります。Windowsでは自動テストだけを通していて、実機のClaude Desktopでは未確認です。

## 本家との一致と速さ

- 対数密度、勾配、分析、最適化、EDAの結果を、本家2.3.0の出力と自動テストで照合しています
- 学習後のROIの平均も、本家のサンプルデータの8つのモデルで比べました。差は最大約1%で、乱数によるずれの範囲です
- 学習の速さは、20地域×156週の地域別モデルで本家の81〜178倍、8つのモデル全体では13〜178倍でした。データとCPUによって変わります
- この表は0.3.0と同じ計算での計測です。0.4.1で学習の計算を書き直し、地域別のモデルでは、勾配1回の計算がさらに約3〜5倍速くなりました。本家とは測り直していません
- 学習中の最大メモリは9〜80MBで、本家は1.5〜2.0GBでした

| モデル | こちら | 本家 | 倍率 |
|---|---:|---:|---:|
| 全国 | 0.7秒 | 33秒 | 41〜56倍 |
| 全国、リーチと頻度 | 1.1秒 | 45秒 | 42〜44倍 |
| 全国、オーガニックメディア | 1.8秒 | 70秒 | 37〜41倍 |
| 地域別 | 17秒 | 32分 | 81〜178倍 |
| 地域別、リーチと頻度 | 19秒 | 14分 | 35〜46倍 |
| 地域別、オーガニックメディア | 85秒 | 25分 | 13〜18倍 |
| 地域別、検索量が統制変数 | 21秒 | 25分 | 63〜74倍 |
| 地域別、フルファネル | 30秒 | 41分 | 63〜96倍 |

<sub>[GitHub Actionsの標準のLinux環境](docs/benchmark/2026-12-22.md)(4スレッド)で、乱数を変えて3回ずつ測りました。時間とメモリは中央値、倍率は3回の幅です。どちらもCPUだけを使い、4チェーン、準備1,000回、保存4,000回、倍精度です。GPUで動かした本家とは比べていません。本家は2.3.0(JAX 0.12.2)で、時間にはJAXのコンパイルを、メモリにはPythonとJAXの読み込みを含みます。オーガニックメディアの2つは、値引きなどの施策の列を外して比べました。検索量を統制変数にしたモデルとフルファネルでは、1回の学習から得られる実質的なサンプル数(最小ESS)が、本家の5〜7割と少なめです。[変更前の版も含めた計測](docs/benchmark/2026-12-22-before-after.md)もあります。</sub>

本家の機能のうち、MLflow連携など、Python環境向けのものには対応しません。一覧は [UPSTREAM.md](UPSTREAM.md) にあります。

## 使い方の詳細

- ツール: `find_csv`、`preview_file`、`register_dataset`、`run_eda`、`prior_from_experiments`、`fit_model`、`get_run`、`cancel_run`、`get_results`、`optimize_budget`、`create_report`、`create_eda_report`、`export_for_python`、`open_dashboard`、`list_items`
- レポートは2種類。学習の結果(`create_report`)と、学習前のデータ確認(`create_eda_report`)。どちらも、ネットにつながらなくても開ける1つのHTMLと、同じページのPowerPointを作る
- PowerPointは、文字、表、図形を編集できる。推定と実績のグラフは、Excelのデータが付いたPowerPointのグラフ。ほかのグラフは図形
- 通貨と、チャネルなどの表示名を指定できる。レポートと管理画面はライトとダークを切り替えられ、最初はPCの設定に合わせる。印刷とPowerPointは常にライト
- `~/Meridian/reports/template.html` を写して直せば、見た目や構成を変えられる。そのときはPowerPointを作らない
- `export_for_python` は、入力データ、モデルの設定、事前分布とサンプルを、本家2.3.0の保存形式(`.binpb`)で `~/Meridian/reports` に書き出す。読み込み方は[下](#本家のpythonで開く)にある
- 学習は別プロセスで動き、Claudeを閉じても続く。同時に走るのは1つだけ
- 保存先は `~/Meridian`(`MERIDIAN_HOME` で変更可)。一覧は `meridian.db`(SQLite)、登録したCSVの写しと学習済みモデルはファイル
- 読めるCSVは、開いているプロジェクト、`MERIDIAN_DATA_DIR`、`~/Meridian/inbox`、ダウンロードフォルダの `meridian-*` だけ
- 管理画面は、Claudeに「管理画面を開いて」と頼むとブラウザで開く。プロジェクト、学習の進み具合と中止、レポートを見られ、CSVを置ける。このPCの中だけで動き(`127.0.0.1:47800`、ふさがっていれば別の番号)、Claudeを閉じても続き、30分使わなければ終わる
- 管理画面のモデルの「シナリオを試す」で、チャネルごとの広告費をスライダーで動かし、増分成果とROIの見込みを90%区間つきで見られる。条件はURLに残る
- 管理画面にログインはない。同じPCのほかのプログラムや利用者からは開ける

### 本家のPythonで開く

Claudeに「このモデルをPythonの本家Meridianで読めるように書き出して」と頼むと、ファイルができます。学習していないデータも書き出せます。

```sh
pip install "google-meridian[schema]==2.3.0"
```

```python
from meridian.analysis import analyzer
from meridian.schema.serde import meridian_serde

mmm = meridian_serde.load_meridian("書き出したファイル.binpb")
mmm.input_data  # 入力データ
analyzer.Analyzer(meridian=mmm).summary_metrics()  # チャネルごとのROIなど
```

- 設定の違う27通りのモデルを本家で読み込み、対数密度、ROI、貢献度、ベースラインが一致することを確かめた(`crates/meridian/reference/export.py`)
- フルファネルのモデルは、KPIと中間指標の2つのファイルになる。本家の形式には2つのつながりを書く場所がないので、経路を合わせた効果は `get_results` で見る
- 本家の形式ではリーチが整数なので、小数は四捨五入する
- 本家は、有料メディアの事前分布の種類(ROIや貢献度など)を、リーチと頻度のあるチャネルとないチャネルのそれぞれに1つしか持てない。これより細かく分けたモデルは書き出せない
- 逆向き、つまり本家で保存したモデルの読み込みはできない

### 本家なしで、本家のコードを動かす

本家を使うPythonのコードに1行足すと、本家、JAX、TensorFlowをインストールしていなくても動きます。本家2.3.0のPythonコードはパッケージに入っていて、学習と、分析や最適化の重い部分をRustに、ほかのJAXの計算をNumPyに置き換えています。[Releases](https://github.com/hirakawat-hmp/meridian-rs/releases/latest) から、OSに合う `.whl` をダウンロードして入れます。Python 3.11以降で動き、Rustは要りません。

```sh
pip install meridian_rs-*.whl
```

Releasesにないもの(Arm版のLinuxなど)や、手元で変えたものは、Rustを入れて `pip install ./crates/meridian-py` でビルドします。`meridian-rs` という名前ではPyPIに公開していないので、`pip install meridian-rs` では入れないでください。

```python
import meridian_rs as meridian  # この行だけ足す。import meridian があれば置き換える
from meridian.model import model, spec

mmm = model.Meridian(input_data=data, model_spec=spec.ModelSpec())
mmm.sample_posterior(n_chains=4, n_adapt=1000, n_burnin=500, n_keep=1000)
```

- 学習、分析、最適化、レポート、学習前の確認、モデルの保存と読み込みが動く。MLflow連携とGeoXはまだ動かない
- 保存したモデル(`meridian.schema`、`.binpb`)は、本家2.3.0とどちらの向きにも読み合える
- 設定の違う28通りのモデルで、対数密度と、保存される変数の名前、形、値が本家と一致し、6通りのモデルで、ROI、反応曲線、最適化などの結果がJAX版と一致することを確かめている(`crates/meridian-py/tests`)
- 分析、最適化、レポートは、CPUで動かすJAX版とほぼ同じ速さ。本家の入門ノートブックを4チェーン、250サンプルに減らして4コアで1回ずつ測ると、結果のレポートは78秒(JAX版は69秒)、予算の最適化は43秒(同54秒)だった
- `meridian_rs` は、ほかの `meridian` のimportより先に書く。本家が入っていても、パッケージの中のコードを使う
- `tensorflow_probability.substrates.jax` で作った事前分布はそのまま使える。`jax` や `jax.numpy` を直接使う行は、NumPyに書き換える
- 乱数は本家と違うので、同じ `seed` でも本家と同じサンプルにはならない
- `n_burnin` の間も、サンプラーの調整を続ける
- `max_tree_depth` などの本家のサンプラーだけの設定は、警告を出して無視する。途中からの再開(`current_state`)も同じ
- 事前分布は、本家の既定で使うものと、正規、半正規、対数正規、一様、切断正規、ベータ、ガンマ、定数に対応する。ほかはエラーになる

### Dockerで動かす

MCPサーバーと管理画面を、HTTPの1つのポートで出します。1人で使う前提で、利用者ごとにデータは分かれません。

```sh
docker build -t meridian-mcp .
export MERIDIAN_TOKEN=$(openssl rand -hex 32)
docker run -d --init --name meridian -p 127.0.0.1:47800:47800 -v meridian:/data -e MERIDIAN_TOKEN meridian-mcp
claude mcp add --transport http meridian http://localhost:47800/mcp --header "Authorization: Bearer $MERIDIAN_TOKEN"
```

- 管理画面は `http://localhost:47800`。ログインを求められたら、ユーザー名は何でもよく、パスワードにトークンを入れる
- 読めるCSVは `inbox` にあるものだけ。管理画面のプロジェクトのページから置く
- データはボリューム(`/data`)に残る。コンテナを止めると、学習も止まる
- 別のポートやホスト名で使うときは、`-e MERIDIAN_URL=https://meridian.example.com` のように、ブラウザから見えるURLを渡す。レポートなどのURLがこれになり、このホストへの接続も受け付ける
- 通信は暗号化しない。ほかのPCから使うときは、HTTPSのプロキシを前に置く。プロキシは元のHostをそのまま渡す(nginxなら `proxy_set_header Host $host;`、標準以外のポートなら `$http_host`)
- Dockerを使わずに `meridian-mcp serve` でも動く。待ち受けは `127.0.0.1:47800` で、`serve <IP>:<ポート>` で変えられる。`127.0.0.1` 以外では `MERIDIAN_TOKEN` が必須

## 開発

```sh
cargo build --release
claude mcp add meridian -e MERIDIAN_DATA_DIR=<CSVのあるフォルダ> -- "$PWD/target/release/meridian-mcp"
```

- `crates/meridian-mcp`: stdioとHTTPのMCPサーバー、レポート、管理画面
- `crates/meridian`: 学習エンジン。ファイルやOSに依存しないライブラリ
- `crates/meridian-py`: 本家のPython版を置き換えるパッケージ `meridian_rs`。本家のコードは、ビルドのときにPyPIから取ってきて入れる
- `plugin`: 本家のスキル4つをこのMCPのツールに合わせて直したものと、配布用のファイルを作るスクリプト

<details>
<summary>配布用のファイルを作る</summary>

```sh
cargo build --release
plugin/package.sh target/release
claude --plugin-dir target/dist/meridian-mcp-plugin.zip
```

- `target/dist/meridian-mcp-plugin.zip`: Claude Code用。スキルとMCPサーバーの両方が入る。上の `claude mcp add` は不要
- `target/dist/meridian-mcp.mcpb`: Claude Desktopのチャット用。MCPサーバーだけが入る。プラグインのアップロード画面では選べないので、設定の「拡張機能」→「詳細設定」→「拡張機能をインストール…」から入れる。Macで、管理画面を開くところまで確認済み(学習とレポートは未確認)
- `target/dist/meridian-<スキル名>.zip`: Claude Desktopにアップロードするスキル。4つある。中身はプラグインのスキルと同じ
- 手元で作ると、そのPCのOSとCPU用になる。`package.sh` に渡すフォルダに `meridian-mcp` と `meridian-mcp.exe` の両方を置くと、1つでMacとWindowsの両方に対応する
- `v` で始まるタグをプッシュすると、GitHub ActionsがMac(Apple SiliconとIntel)とWindowsのビルドと、Mac、Windows、Linux用のPythonのパッケージをまとめてReleasesに載せる(`release.yml`)。その前に、`crates/meridian-mcp` と `crates/meridian-py` のバージョンをそろえて上げる
- Actionsの画面から手動で動かすと、Releasesには載せず、テスト、ビルド、まとめるところまでを確かめる

</details>

<details>
<summary>学習エンジンの構成と、本家との比較のやり直し方</summary>

- `data` / `model` / `sample`: CSVの読み込み、全国・地域別モデル、有料・オーガニックメディア、リーチと頻度、アドストック、Hill(チャネルごとに無効化可)、ノット、事前分布(ROI、限界ROI、寄与度、係数)、NUTSによる学習
- `analysis`: 貢献度、ROI、限界ROI、CPIK、ベースライン、反応曲線、最適頻度
- `eda`: 学習前のデータの確認(相関、VIF、ばらつきと外れ値、費用と媒体量の矛盾、地域・時間との共線性、人口との相関、事前分布から見た負のベースラインの確率)
- `health`: 学習後のモデルの確認(R-hat、負のベースライン、事後予測、当てはまり、ROIの妥当性など)と、本家と同じ健全性スコア
- `optimize`: 予算最適化(固定予算、目標ROI、目標限界ROI、複数のモデル)。頻度のあるチャネルは最適頻度に移す
- `plan` / `calibration`: 将来の計画の読み込みと、実験の結果からのROIの事前分布
- フルファネル: `Analyzer::with_mediator` で指名検索などの中間指標のモデルをつなぐと、上の分析と最適化に間接効果が加わる。`roi_decomposition` と `adstock_decay` で間接効果とそれ以外に分けられる

```sh
cargo test                                     # 本家の対数密度・勾配・分析結果との照合を含む
cargo run --release --example bench            # 勾配1回と学習1回の時間。計算部分を変えたら前後で比べる
cargo run --release --example fit national     # サンプルデータで学習し、結果をJSONで出力(geoも可)
cargo run --release --example funnel           # 本家のフルファネルのノートブックと同じ分析と最適化
```

### 本家との比較

`crates/meridian/reference` で実行します。

```sh
# tests/data/density.json(本家の対数密度と勾配)を作り直す
MERIDIAN_BACKEND=jax uv run --python 3.12 --with google-meridian==2.3.0 density.py
# tests/data/eda.json(本家のEDAの結果)を作り直す
MERIDIAN_BACKEND=jax uv run --python 3.12 --with google-meridian==2.3.0 eda.py
# crates/meridian-py/tests/data/results.npz(Pythonのパッケージのテスト用)の作り直し方は、crates/meridian-py/tests/reference.pyの冒頭
# tests/data/analysis.json(本家の分析と最適化の結果)を作り直す。手順はanalysis.pyの冒頭
# 両方で学習し、ROIなどの事後分布を並べる
uv run --python 3.12 --with google-meridian==2.3.0 posterior.py national
```

</details>

## ライセンス

[Apache License 2.0](LICENSE)。本家のスキルを直して含んでいて、Pythonのパッケージには本家のPythonコードをそのまま含んでいます(Copyright The Meridian Authors、変更点は [UPSTREAM.md](UPSTREAM.md))。テスト用のCSVは本家のサンプルデータを写したものです([出典](crates/meridian/tests/data/README.md))。配布する実行ファイルとPythonのパッケージには、使っているライブラリのライセンス一覧(`THIRD_PARTY_LICENSES.txt`)を同梱しています。
