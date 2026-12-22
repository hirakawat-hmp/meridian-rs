# 本家 Google Meridian との対応

このリポジトリの計算は、本家 [google/meridian](https://github.com/google/meridian) の2.3.0相当です。

確認済みの版: 2.3.0

`.github/workflows/upstream.yml` が1日1回、本家の `CHANGELOG.md` を見て、上の版より新しいものごとにIssueを1つ立てます。Issueの内容に対応するか、対応しないと決めたら、上の版を書き換えてください。

## 未対応の機能

- 時変のメディア効果(`ModelSpec.changepoints`、2.3.0で追加)
- 複数モデルの予算最適化(`MultiModelBudgetOptimizer`、2.3.0で追加)
- ROIの較正期間、ホールドアウト、較正実験
- 非メディア施策
- ノットの自動選択(AKS)
