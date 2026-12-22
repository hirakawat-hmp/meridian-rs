# meridian-mcp

[Google Meridian](https://github.com/google/meridian) 2.3.0 をRustで書き直し、MCPサーバーとして提供するためのリポジトリです。

## 今できること(段階1: 基本モデル)

`crates/meridian` に、CSVの読み込み、全国・地域別モデル、有料メディア、アドストック、Hill、ノット、ROI事前分布、NUTSによる学習があります。

```sh
cargo test                                     # 本家の対数密度・勾配との照合を含む
cargo run --release --example fit national     # サンプルデータで学習し、結果をJSONで出力(geoも可)
```

## 本家との比較

`crates/meridian/reference` で実行します。

```sh
# tests/data/density.json(本家の対数密度と勾配)を作り直す
MERIDIAN_BACKEND=jax uv run --python 3.12 --with google-meridian==2.3.0 density.py
# 両方で学習し、ROIなどの事後分布を並べる
uv run --python 3.12 --with google-meridian==2.3.0 posterior.py national
```
