# 資源制限と予算の仕様例

### limit-001 巨大量指定子の展開による命令数上限超過

主根拠：`[limit.compile]`

期待規則：`[limit.compile]`

**パターン：**

```text
a{5000}
```

**期待結果：**

| 操作 | 上限・予算 | 結果 | 値 |
|---|---|---|---|
| `compile` | 既定 | LimitExceeded | `—` |

### limit-002 予算不足による検索中断

主根拠：`[budget.model]`

期待規則：`[budget.model]`

**パターン：**

```text
[a-z]+
```

**入力：**

```text
abcdefghij
```

**期待結果：**

| 操作 | 上限・予算 | 結果 | 値 |
|---|---|---|---|
| `captures` | `budget=1` | BudgetExceeded | `—` |
