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
- **学習**: 全国・地域別、リーチと頻度、オーガニックメディア、フルファネルのモデルに対応する
- **予算の最適化**: 総額を固定した配分と、目標ROIからの逆算
- **レポート**: ネットにつながらなくても開けるHTMLと、文字や図形を編集できるPowerPointを、同じ内容で作る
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

[Releases](https://github.com/hirakawat-hmp/meridian-rs/releases/latest) から、使うものを1つダウンロードします。どちらもMac(Apple SiliconとIntel)とWindowsに対応します。

| 使う場所 | ファイル | 入れ方 |
|---|---|---|
| Claude Desktopのチャット | `meridian-mcp.mcpb` | 設定の「拡張機能」→「詳細設定」→「拡張機能をインストール…」 |
| Claude Code | `meridian-mcp-plugin.zip` | `claude --plugin-dir meridian-mcp-plugin.zip`。分析の進め方をまとめたスキルも入る |

入れたら、Claudeに「管理画面を開いて」「このCSVで広告の効果を分析して」のように頼みます。

> [!NOTE]
> 実行ファイルに署名がないため、OSに警告されたり、起動を止められたりすることがあります。Windowsでは自動テストだけを通していて、実機のClaude Desktopでは未確認です。

## 本家との一致と速さ

- 対数密度、勾配、分析、最適化、EDAの結果を、本家2.3.0の出力と自動テストで照合しています
- 本家のサンプルデータ8種類の学習時間は、本家の7.6〜23分の1でした。20地域×156週、有料4チャネルの地域別モデルでは、49.0秒に対して本家は374.4秒です
- 学習中の最大メモリは5〜29MBで、本家は1.4〜1.9GBでした。本家のうち約1.1GBは、学習前の読み込みで使う分です
- 学習後のROIの平均は、地域別の4種類では本家とよく合います(差は最大3%)。全国のモデルは、長く学習すれば合いますが、通常の長さでは乱数しだいでばらつきます(リーチと頻度のサンプルのあるチャネルで、乱数10通りのROIの平均が2.19〜3.18)。フルファネルの2段目では最大13%ずれたチャネルがあり、原因を調べています

<sub>[GitHub Actionsの標準のLinux環境](https://github.com/hirakawat-hmp/meridian-rs/actions/runs/51006748569)(4スレッド、CPUのみ)で、それぞれ3回測った中央値。倍率は、各回の比の中央値。どちらも4チェーン、準備1,000回、保存1,000回、倍精度。本家は2.3.0(JAX 0.12.2)で、時間はJAXのコンパイルを含みます。GPUで動かした本家とは比べていません。全国のモデルでは、1回の学習から得られる実質的なサンプル数(最小ESS)が、本家の2〜3割と少なめです。</sub>

本家の機能のうち、ROIの較正期間、ホールドアウト、非メディア施策などには未対応です。一覧は [UPSTREAM.md](UPSTREAM.md) にあります。

## 使い方の詳細

- ツール: `find_csv`、`preview_file`、`register_dataset`、`run_eda`、`fit_model`、`get_run`、`cancel_run`、`get_results`、`optimize_budget`、`create_report`、`create_eda_report`、`open_dashboard`、`list_items`
- レポートは2種類。学習の結果(`create_report`)と、学習前のデータ確認(`create_eda_report`)。どちらも、ネットにつながらなくても開ける1つのHTMLと、同じページのPowerPointを作る
- PowerPointは、文字、表、図形を編集できる。推定と実績のグラフは、Excelのデータが付いたPowerPointのグラフ。ほかのグラフは図形
- 通貨と、チャネルなどの表示名を指定できる。レポートと管理画面はライトとダークを切り替えられ、最初はPCの設定に合わせる。印刷とPowerPointは常にライト
- `~/Meridian/reports/template.html` を写して直せば、見た目や構成を変えられる。そのときはPowerPointを作らない
- 学習は別プロセスで動き、Claudeを閉じても続く。同時に走るのは1つだけ
- 保存先は `~/Meridian`(`MERIDIAN_HOME` で変更可)。一覧は `meridian.db`(SQLite)、登録したCSVの写しと学習済みモデルはファイル
- 読めるCSVは、開いているプロジェクト、`MERIDIAN_DATA_DIR`、`~/Meridian/inbox`、ダウンロードフォルダの `meridian-*` だけ
- 管理画面は、Claudeに「管理画面を開いて」と頼むとブラウザで開く。プロジェクト、学習の進み具合と中止、レポートを見られ、CSVを置ける。このPCの中だけで動き(`127.0.0.1:47800`、ふさがっていれば別の番号)、Claudeを閉じても続き、30分使わなければ終わる
- 管理画面のモデルの「シナリオを試す」で、チャネルごとの広告費をスライダーで動かし、増分成果とROIの見込みを90%区間つきで見られる。条件はURLに残る
- 管理画面にログインはない。同じPCのほかのプログラムや利用者からは開ける

## 開発

```sh
cargo build --release
claude mcp add meridian -e MERIDIAN_DATA_DIR=<CSVのあるフォルダ> -- "$PWD/target/release/meridian-mcp"
```

- `crates/meridian-mcp`: PCの中だけで動くstdioのMCPサーバー、レポート、管理画面
- `crates/meridian`: 学習エンジン。ファイルやOSに依存しないライブラリ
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
- 手元で作ると、そのPCのOSとCPU用になる。`package.sh` に渡すフォルダに `meridian-mcp` と `meridian-mcp.exe` の両方を置くと、1つでMacとWindowsの両方に対応する
- `v` で始まるタグをプッシュすると、GitHub ActionsがMac(Apple SiliconとIntel)とWindowsのビルドをまとめてReleasesに載せる(`release.yml`)。Actionsの画面から手動で動かすと、Releasesには載せず、ビルドとまとめるところまでを確かめる

</details>

<details>
<summary>学習エンジンの構成と、本家との比較のやり直し方</summary>

- `data` / `model` / `sample`: CSVの読み込み、全国・地域別モデル、有料・オーガニックメディア、リーチと頻度、アドストック、Hill(チャネルごとに無効化可)、ノット、ROI事前分布、NUTSによる学習
- `analysis`: 貢献度、ROI、限界ROI、CPIK、ベースライン、反応曲線、最適頻度
- `eda`: 学習前のデータの確認(相関、VIF、ばらつきと外れ値、費用と媒体量の矛盾、地域・時間との共線性、人口との相関、事前分布から見た負のベースラインの確率)
- `health`: 学習後のモデルの確認(R-hat、負のベースライン、事後予測、当てはまり、ROIの妥当性など)と、本家と同じ健全性スコア
- `optimize`: 予算最適化(固定予算、目標ROI、目標限界ROI)。頻度のあるチャネルは最適頻度に移す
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
# tests/data/analysis.json(本家の分析と最適化の結果)を作り直す。手順はanalysis.pyの冒頭
# 両方で学習し、ROIなどの事後分布を並べる
uv run --python 3.12 --with google-meridian==2.3.0 posterior.py national
```

</details>

## ライセンス

[Apache License 2.0](LICENSE)。本家のスキルを直して含んでいます(Copyright The Meridian Authors、変更点は [UPSTREAM.md](UPSTREAM.md))。テスト用のCSVは本家のサンプルデータを写したものです([出典](crates/meridian/tests/data/README.md))。配布する実行ファイルには、使っているライブラリのライセンス一覧(`THIRD_PARTY_LICENSES.txt`)を同梱しています。
