# 本家 Google Meridian との対応

このリポジトリの計算は、本家 [google/meridian](https://github.com/google/meridian) の2.3.0相当です。

確認済みの版: 2.3.0

`.github/workflows/upstream.yml` が1日1回、本家の `CHANGELOG.md` を見て、上の版より新しいものごとにIssueを1つ立てます。Issueの内容に対応するか、対応しないと決めたら、上の版を書き換えてください。

## スキル

`plugin/skills` は、本家の `skills/`(コミット `bd907b353b9d8847c4aa28bc25eaa69ed79a7e00`、2026-12-18)をMCPのツールに合わせて直したものです。無変更のものを先にコミットしたので、変更点はこのリポジトリの差分で追えます。ライセンスは本家と同じApache-2.0(`LICENSE`)です。

| 本家のファイル | 変更 |
|---|---|
| `meridian_doc_consultant` | Python版との違い(`references/differences.md`)を先に読む手順を追加。`documentation_map.md` は無変更 |
| `meridian_model_building` | Pythonの部分をツールの呼び出しに置き換え、CSVの整形とフルファネルの手順を追加。`script_template.md` は削除。`data_builder_template.md` は `column_mapping.md`、`model_spec_template.md` は `model_spec.md` に改名 |
| `meridian_budget_optimization` | `optimize_budget` に置き換え。`load_model.md` は削除 |
| `meridian_result_visualization` | `get_results` と `create_report` に置き換え、テンプレートの直し方を追加。`load_model.md` は削除。`results_summary.md` は `report.md` に改名 |
| `meridian_scenario_planner` | 入れていない(Looker StudioとColab向けのため)。代わりに、管理画面のシナリオプランナーを使う |

確認の回数も減らしました。本家はファイルの置き場所やコードの断片にも承認を求めますが、ここでは列の対応、モデルの設定とEDAの指摘、予算の条件だけにしています。

本家の `skills/` が変わったら、上のコミットからの差分だけを見て取り込み、コミットを書き換えてください。

## 未対応の機能

- 時変のメディア効果(`ModelSpec.changepoints`、2.3.0で追加)
- 複数モデルの予算最適化(`MultiModelBudgetOptimizer`、2.3.0で追加)
- 実験結果からROIの事前分布を作る機能(`CalibrationBuilder`)
- ノットの自動選択(AKS)
- ROI以外の事前分布(有料媒体の限界ROI・寄与度・係数、費用のない媒体と非メディア施策の係数)
- ベースラインの合計を負にしない設定(`allows_negative_aggregate_baseline`)
- 新しいデータでの予測と予算最適化(`new_data`)
- 地域や日付に分かれていない広告費の入力
- MCPのツールで地域を絞った結果と予算(ライブラリにはある)

本家の保存形式の読み書き、MLflow連携、Looker Studio向けの出力には対応しません(Python環境向けのため)。
