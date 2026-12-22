# meridian-rs

[Google Meridian](https://github.com/google/meridian) 2.3.0 をRustで書き直し、MCPサーバーとして提供するためのリポジトリです。

個人が作っている非公式の実装です。Googleの公式版ではなく、Googleによる承認や支援も受けていません。

## MCPサーバー

`crates/meridian-mcp` は、PCの中だけで動くstdioのMCPサーバーです。外部とは通信しません。

```sh
cargo build --release
claude mcp add meridian -e MERIDIAN_DATA_DIR=<CSVのあるフォルダ> -- "$PWD/target/release/meridian-mcp"
```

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
- Windowsでは未確認

## プラグイン

本家のスキル4つをこのMCPのツールに合わせて直したもの(変更点は [UPSTREAM.md](UPSTREAM.md))と、MCPサーバーを1つのファイルにまとめます。

```sh
cargo build --release
plugin/package.sh target/release
claude --plugin-dir target/dist/meridian-mcp-plugin.zip
```

- `target/dist/meridian-mcp-plugin.zip`: Claude Code用。スキルとMCPサーバーの両方が入る。上の `claude mcp add` は不要
- `target/dist/meridian-mcp.mcpb`: Claude Desktopのチャット用。MCPサーバーだけが入る。プラグインのアップロード画面では選べないので、設定の「拡張機能」→「詳細設定」→「拡張機能をインストール…」から入れる。Macで、管理画面を開くところまで確認済み(学習とレポートは未確認)
- 手元で作ると、そのPCのOSとCPU用になる。`package.sh` に渡すフォルダに `meridian-mcp` と `meridian-mcp.exe` の両方を置くと、1つでMacとWindowsの両方に対応する
- `v` で始まるタグをプッシュすると、GitHub ActionsがMac(Apple SiliconとIntel)とWindowsのビルドをまとめてReleasesに載せる(`release.yml`)。Actionsの画面から手動で動かすと、Releasesには載せず、ビルドとまとめるところまでを確かめる
- 署名はない。ほかのPCでは、OSに止められるおそれがある

## 学習エンジン(段階2: フルファネルまで)

`crates/meridian` はファイルやOSに依存しないライブラリです。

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

## 本家との比較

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

## ライセンス

[Apache License 2.0](LICENSE)。本家のスキルを直して含んでいます(Copyright The Meridian Authors、変更点は [UPSTREAM.md](UPSTREAM.md))。テスト用のCSVは本家のサンプルデータを写したものです([出典](crates/meridian/tests/data/README.md))。
