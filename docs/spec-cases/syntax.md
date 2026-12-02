# エスケープと構文の仕様例

### syntax-001 共通エスケープと `\u{H}` による文字範囲

主根拠：`[escape.common]`

**パターン：**

```text
[\u{3042}-\u{304A}]+
```

**入力：**

```text
あいう
```

**期待結果：**

| 操作 | 上限・予算 | 結果 | 値 |
|---|---|---|---|
| `full_match` | 既定 | Match | `—` |

### syntax-002 `\d` は未定義エスケープとして拒否

主根拠：`[escape.unknown]`

期待規則：`[escape.unknown]`

**パターン：**

```text
\d+
```

**期待結果：**

| 操作 | 上限・予算 | 結果 | 値 |
|---|---|---|---|
| `compile` | 既定 | SyntaxError | `offset=0` |

### syntax-003 末尾の単独バックスラッシュは拒否

主根拠：`[escape.unknown]`

期待規則：`[escape.unknown]`

**パターン：**

```text
abc\
```

**期待結果：**

| 操作 | 上限・予算 | 結果 | 値 |
|---|---|---|---|
| `compile` | 既定 | SyntaxError | `offset=3` |

### syntax-004 先読みグループは未対応構文として拒否

主根拠：`[syntax.group]`

期待規則：`[syntax.group]`

**パターン：**

```text
(?=a)
```

**期待結果：**

| 操作 | 上限・予算 | 結果 | 値 |
|---|---|---|---|
| `compile` | 既定 | SyntaxError | `offset=0` |

### syntax-005 重複する名前付きキャプチャは拒否

主根拠：`[syntax.group]`

期待規則：`[syntax.group]`

**パターン：**

```text
(?<x>a)(?<x>b)
```

**期待結果：**

| 操作 | 上限・予算 | 結果 | 値 |
|---|---|---|---|
| `compile` | 既定 | SyntaxError | `offset=7` |

### syntax-006 空の文字集合は拒否

主根拠：`[class.syntax]`

期待規則：`[class.syntax]`

**パターン：**

```text
[]
```

**期待結果：**

| 操作 | 上限・予算 | 結果 | 値 |
|---|---|---|---|
| `compile` | 既定 | SyntaxError | `offset=0` |

### syntax-007 逆転した文字範囲は拒否

主根拠：`[class.syntax]`

期待規則：`[class.syntax]`

**パターン：**

```text
[z-a]
```

**期待結果：**

| 操作 | 上限・予算 | 結果 | 値 |
|---|---|---|---|
| `compile` | 既定 | SyntaxError | `offset=1` |

### syntax-008 未知の名前付き文字クラスは拒否

主根拠：`[class.named]`

期待規則：`[class.named]`

**パターン：**

```text
[[:foo:]]
```

**期待結果：**

| 操作 | 上限・予算 | 結果 | 値 |
|---|---|---|---|
| `compile` | 既定 | SyntaxError | `offset=1` |

### syntax-009 名前付き文字クラス `[:digit:]` は ASCII 数字のみ一致

主根拠：`[class.named]`

**パターン：**

```text
^[[:digit:]]+$
```

**入力：**

```text
0123
```

**期待結果：**

| 操作 | 上限・予算 | 結果 | 値 |
|---|---|---|---|
| `full_match` | 既定 | Match | `—` |

### syntax-010 `.` は LF に一致しない

主根拠：`[syntax.dot]`

**パターン：**

```text
^.$
```

**入力（16進数）：**

```text
0A
```

**期待結果：**

| 操作 | 上限・予算 | 結果 | 値 |
|---|---|---|---|
| `full_match` | 既定 | NoMatch | `—` |

### syntax-011 スコープなしのインラインフラグは構文エラー

主根拠：`[syntax.group]`
期待規則：`[syntax.group]`

**パターン：**

```text
(?i)a
```

**期待結果：**

| 操作 | 上限・予算 | 結果 | 値 |
|---|---|---|---|
| `compile` | 既定 | SyntaxError | `offset=0` |

### syntax-012 重複インラインフラグは構文エラー

主根拠：`[syntax.group]`
期待規則：`[syntax.group]`

**パターン：**

```text
(?ii:a)
```

**期待結果：**

| 操作 | 上限・予算 | 結果 | 値 |
|---|---|---|---|
| `compile` | 既定 | SyntaxError | `offset=0` |

### syntax-013 否定インラインフラグは構文エラー

主根拠：`[syntax.group]`
期待規則：`[syntax.group]`

**パターン：**

```text
(?-i:a)
```

**期待結果：**

| 操作 | 上限・予算 | 結果 | 値 |
|---|---|---|---|
| `compile` | 既定 | SyntaxError | `offset=0` |

### syntax-014 未知のインラインフラグは構文エラー

主根拠：`[syntax.group]`
期待規則：`[syntax.group]`

**パターン：**

```text
(?s:a)
```

**期待結果：**

| 操作 | 上限・予算 | 結果 | 値 |
|---|---|---|---|
| `compile` | 既定 | SyntaxError | `offset=0` |

### syntax-015 `i` フラグ有効時の否定文字集合は展開後に反転する

主根拠：`[syntax.group]`

**パターン：**

```text
^(?i:[^a])$
```

**入力：**

```text
A
```

**期待結果：**

| 操作 | 上限・予算 | 結果 | 値 |
|---|---|---|---|
| `full_match` | 既定 | NoMatch | `—` |

### syntax-016 `i` フラグ有効時の範囲 `[Z-a]` は両端の英字のみ展開し記号を保つ

主根拠：`[syntax.group]`

**パターン：**

```text
^(?i:[Z-a]+)$
```

**入力：**

```text
A[z
```

**期待結果：**

| 操作 | 上限・予算 | 結果 | 値 |
|---|---|---|---|
| `full_match` | 既定 | Match | `—` |

### syntax-017 `i` フラグは非 ASCII 文字を同一視しない

主根拠：`[syntax.group]`

**パターン：**

```text
^(?i:é)$
```

**入力：**

```text
É
```

**期待結果：**

| 操作 | 上限・予算 | 結果 | 値 |
|---|---|---|---|
| `full_match` | 既定 | NoMatch | `—` |

### syntax-018 `i` フラグ有効時の名前付きクラス `[:lower:]` は大文字にも一致する

主根拠：`[syntax.group]`

**パターン：**

```text
^(?i:[[:lower:]]+)$
```

**入力：**

```text
AbC
```

**期待結果：**

| 操作 | 上限・予算 | 結果 | 値 |
|---|---|---|---|
| `full_match` | 既定 | Match | `—` |
