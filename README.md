# Risp

Rustの型システムを持つLispライクなプログラミング言語。LLVM経由でネイティブバイナリにコンパイルされる。

- 言語名: **Risp** (Rust + Lisp)
- 拡張子: **`.rsp`**
- バックエンド: **LLVM** (inkwell)

## ゴール

- S式構文を採用したLisp系言語
- Rust由来の静的型システム（i32 / i64 / f32 / f64 / bool / str など）
- LLVMバックエンドによるネイティブコード生成
- 構文マクロ（`defmacro`。導入する `let`/`match` 束縛は衛生的、テンプレート内の自由識別子は呼び出し側解決）と struct / enum / trait/impl / ジェネリクス単相化、所有権・借用・`Rc`/`Weak`/`Vec`・モジュール・REPL まで実装済み

## 現状（実装済み機能）

LLVMでネイティブコンパイルして実行でき、型システム・所有権/借用・`Rc`/`Weak`/`Vec`・trait/impl・ジェネリクス単相化・構文マクロ・モジュール/再エクスポート・REPL が動作する。

```sh
$ cargo risp run examples/hello.rsp
Hello, Risp!

$ cargo risp run examples/cmp_i64.rsp
ok: i64 cmp

$ cargo risp run examples/cmp_f64.rsp
ok: f64 cmp
```

生成物は本物の Mach-O / ELF 実行可能バイナリ（Rustランタイム不要）。

### サポートする型

| 型 | 説明 |
|---|---|
| `i32` | 32bit符号付き整数 |
| `i64` | 64bit符号付き整数 |
| `f32` | 32bit浮動小数点 |
| `f64` | 64bit浮動小数点 |
| `bool` | 真偽値 |
| `str` | 動的文字列（参照カウント / `runtime/risp_rt.c`） |
| `(Array T N)` | 固定長配列（要素は `i32` / `i64` / `f32` / `f64` / `bool`。関数・trait/impl メソッド・ジェネリクスの引数/戻り値可。LLVM first-class aggregate `[N x T]` の値渡し Copy で、`let` / `set!` / 引数 / 戻り値は要素をコピーし、呼び出し先の `aset!` は呼び出し元に影響しない。定数整数リテラルの `aget`/`aset!` が長さ外ならコンパイル時 `ArrayIndexOutOfBounds`、動的 index は実行時境界検査で violation 時に abort。`extern "C"` / ADT フィールド・ペイロード / `Box`・`Rc`・`Weak`・`Vec` の要素型 / `(borrow ...)` 元 / `main` 戻り値は不可） |
| 名前付き型 | `struct` / `enum`（フィールド・ペイロードは数値 / `bool` / `str` / `Box` / `Rc` / `Weak` / `Vec`。Named は直接置けず `Box`/`Rc`/`Weak` 経由。前方参照（相互再帰含む）可）。値渡しでムーブ |
| `(Box T)` | 一意所有のヒープ箱。`(box e)` / `(unbox e)`。ムーブのみ。再帰 ADT 可（`(Box SelfName)`） |
| `(Vec T)` | 一意所有の動的配列。要素は `i32` / `i64` / `f32` / `f64` / `bool` / `str` / `Named` / `(Box T)` / `(Rc T)` / `(Weak T)` / `(Vec T)`（`Box`/`Rc`/`Weak` の内側は payload-safe な型: 数値・`bool`・`str`・`Named`・`Box`・`Rc`・`Vec`。`unit` / `Array` / `Ref` / ネスト `Weak` は不可。`(Vec T)` の要素にジェネリクス型パラメータは不可）。`(vec T)` / `vpush!` / `vpop!` / `vget`（Copy 要素のみ）/ `vget-ref`（ローカル `Vec<Named>` の要素を借用）/ `vlen` |
| `(Rc T)` | 共有所有。`(rc e)` / `(rc-clone e)` / `(rc-deref e)` / `(rc-is-null e)`。ロード時 retain。`rc-deref` は Copy スカラー/`bool` をコピー、`str` / `(Rc U)` は inner を retain してから一時 outer Rc を drop、`Named` はローカル Rc 変数（厳密に `Var`）からのみ `(Ref Named)` として借用トークンを発行する（`Box` / `Vec` ペイロードは `RcDerefMovePayload`、一時 Named は `RcDerefTemporary`、null Rc は `risp runtime error: rc-deref on null Rc` で abort）。`match` は所有 enum 値のみで、`rc-deref`/`borrow` 経由の match-by-ref は未対応 |
| `(Weak T)` | 弱参照。`(downgrade rc)` / `(upgrade w)`（死んでいれば null Rc） |
| `(Ref T)`（表示は `&T`） | 共有借用。パーサが受け付けるのは `(Ref T)` のみで、`&T` は表示専用。LLVM 上は `T` へのポインタ。`(borrow x)` はローカル `Named` 変数（`Var`）のみ受け付け、`(Ref Named)` を返す（scalar/`str`/`Vec` などは不可）。関数引数可、戻り値・ADT フィールド・グローバル不可、ムーブ不可 |

### メモリ管理

- 数値・`bool`・固定長配列・`str` / `(Rc T)` / `(Weak T)`（共有）・`unit` は **Copy**（使用してもムーブしない。`str`/`Rc`/`Weak` は retain）。固定長配列は LLVM の first-class aggregate `[N x T]` として値渡しされ、`let` / `set!` / 関数引数 / 戻り値で要素がコピーされる（参照を共有しない）
- `struct` / `enum`（`Named`）、`(Box T)`、`(Vec T)` は **ムーブ**（消費時に alloca を zero し、スコープ終端 drop と二重解放しない）
- `(set! x v)` は旧値を drop して再束縛（ムーブ済みフラグもクリア）
- `let` は逐次スコープ: 各束縛の初期化子はそれ以前の束縛だけを参照し、同名束縛は後勝ちでシャドウする（借用中は `BorrowShadowed`）。resolver / macroexpand / codegen も同じ順序で扱う
- `while` / `loop` 本体で破棄される owned 結果値は drop、`break` は脱出する内側スコープのローカルを drop/zero、self-TCO は非引数の owned ローカルを drop 後に zero する
- Vec の非 place レシーバ（一時式）と非 place の `Field` base は Move の所有一時値として評価・消費され、ローカル place は Ref で観測される。`vpush!`/`vpop!`/`vget` は後続引数の評価中にレシーバのルートを借用ガードし、ルートの move/`set!`/shadow/Vec 変更を拒否する
- `(set-field! base field value)` は特殊形式で、ローカル struct プレース（`Var` / そこに根ざす `Field` 連鎖）の1フィールドを更新する。`field` は bare ident リテラルで変数評価されない。base が一時式なら `SetFieldTemporary`、`Ref` / `Rc` や非 struct が対象なら `SetFieldTarget`、ムーブ済みルートは `UseAfterMove`。値を評価する間はルートを借用ガードして `set!` / move / shadow / 同一ルートへの `set-field!` / `vpush!` / `vpop!` を拒否し（Copy フィールドの読み取りは可）、借用中のルートは `MutateWhileBorrowed` で拒否する。`Ref` / `Rc` 経由のフィールド更新は不可。旧フィールド値は drop し、新値を所有権ごと格納する
- `(rc-deref e)` は `(Rc T)` のペイロードを読む。Copy スカラー/`bool` はコピー、`str` / `(Rc U)` は inner を retain して所有値として返し（一時 outer Rc の場合は評価後に drop）、`Named` はローカル `Rc` 変数（厳密に `Var`）からのみ `(Ref Named)` として借用トークンを発行する（非 `Var` Named は `RcDerefTemporary`、`Box` / `Vec` ペイロードは `RcDerefMovePayload` で拒否）。null Rc は `risp_rc_null_fail` が `risp runtime error: rc-deref on null Rc` を出して abort する。`match` は所有 enum 値のみを受け付け、`rc-deref`/`borrow` で得た `(Ref Enum)` の match-by-ref は未対応
- `(borrow x)` はローカル `Named` 変数（厳密に `Var`）のみを受け付け、`(Ref Named)`（表示は `&T`）を返す。scalar/`str`/`Vec` などは不可。`(field e f)` はローカル/`(Ref T)` を GEP。`(Ref T)` は関数引数に渡せるが、戻り値・ADT フィールド・グローバルには置けず、ムーブもできない。一時的な `(borrow x)` はその式・呼び出しの間だけ有効で、`let` 束縛した `(Ref T)` はスコープ終端まで借用を保持し、エイリアスは同じ借用トークンを共有する。借用中のソースの move / `set!` / shadow は拒否され、ソースのスコープを脱出する `Ref` は `RefOutlivesSource` になる
- `(vget-ref v i)` はローカル `Vec<Named>` 変数の要素を `(Ref Named)` としてその場で借用し、index を検査する前に `v` に借用トークンを発行する（一時式や非 `Named` 要素は拒否）。借用中は `vlen` などの読み取りは可、再確保/縮小を伴う `vpush!` / `vpop!` は `MutateWhileBorrowed` で拒否され、`v` のムーブ / `set!` / shadow も既存の借用規則で拒否される
- `(vpop! v)` は末尾要素を所有権ごと取り出す（ムーブ要素も可、空 Vec は実行時 abort）。`(vget v i)` は Copy 要素専用で、`Named` / `Box` / `Vec` のようなムーブ要素には `VecGetMoveElem` エラーで `vpop!` / `vget-ref` を案内する
- **関数から `(Ref T)` は返せない**。`(Ref T)` を ADT フィールド／グローバルには置けない → 「呼び出しを超えて参照を延命できない」を制限付きで保証
- **`str`**（`risp_str_*`）と **`(Rc T)`**（`risp_rc_*`）は参照カウント。payload drop は strong==0 時に codegen が `emit_drop`
- **`str` の比較**は `=` / `!=` による内容比較（`risp_str_eq`）のみ。`<` などの順序比較は拒否される。実行時に NUL 終端されるため `\0` エスケープは不可
- **`(Box T)`** / **`(Vec T)`** は一意ヒープ。Vec は要素型ごとのサイズを持ち、`str` / `Rc` / `Weak` 要素は `vget` で retain、Vec の drop で全要素（`Named` / `Box` / `Vec` なら所有権ごと drop 関数を再帰呼び出し）を release してから raw buffer を解放する。`vpop!` は所有権を移してスロットを zero する。再帰 enum（`(Cons (Box List))`）や再帰 `(struct Node [children: (Vec Node)])` は Named 向け drop 関数でコンパイル時再帰を回避
- codegen: `needs_drop` / `emit_drop` / `emit_retain` / `store_owned` / `load_owned`（Move=take / Place=観測）

### 型・名前検証と実行時チェック

- 予約名（組み込み・特殊形式・型キーワード・`__`/`risp_` 接頭辞）は定義名・trait/impl メソッド名に使えない
- `unit` は値の位置（関数引数、`let` 束縛、ADT フィールド/ペイロード、ラッパーの内側、ジェネリクス型引数、trait impl 対象）で拒否される。戻り値・式の結果としては使用可
- `Vec` の要素型は `Type::is_vec_elem_allowed` で検証する（`unit` / `Array` / `Ref` / 不正な `Box`/`Rc`/`Weak` ペイロードは拒否）。ジェネリクスの型テンプレートでは `(Vec T)` のように型パラメータを含む要素を拒否し、単相化後の具体的な引数・戻り値型も再検証する
- 引数・フィールド・variant の重複名を拒否。struct/enum の型宣言は先に登録される 2 パスで、許可されたラッパー（`Box`/`Rc`/`Weak`/`Vec`）経由の Named フィールド/ペイロードは後方宣言を前方参照でき、相互再帰 ADT も書ける。直接の bare Named フィールド/ペイロードは `BadAdtField` で拒否される
- enum ペイロードは省略形（プリミティブ型キーワード / `(` で始まるラッパー型）と明示形 `Variant: Type`（`:` の後ろの型は必須）に対応。bare Named 型は直接置けず Box/Rc/Weak で包む必要があり、`A: Point` は `ADT field/payload type` エラー、`A: (Box Point)` は前方参照（相互再帰含む）も可。省略形で bare 識別子は次 variant 扱いのため `(enum E A Point)` は 2 つの unit variant。省略形ペイロードの直後に別の型キーワードが続く場合は `EnumExtraPayload` パースエラーになり、明示形 `Variant: Type` を案内する
- 式・型のパーサネストはそれぞれ最大 64（`ParseError::NestingTooDeep`、診断 `nesting is too deep`）
- `main` は `[] -> i32` 必須。違反時は実際のシグネチャを含む診断を出す
- 比較: `<` `<=` `>` `>=` は同型の数値のみ（`bool` は `BadOperand` で拒否）。`=` / `!=` は同型の数値・`bool`・`str`（`str` は `risp_str_eq` の内容比較）に対応。struct/enum/unit の等価比較は未対応（`BadOperand`）、`str` の順序比較も拒否される
- 整数・浮動小数: 整数リテラルはコンパイル時に範囲検査（i32 は `IntLitOverflow`、i64 範囲外は字句エラー）。実行時の整数 `+`/`-`/`*` は幅に応じた二の補数 wrap、`/`・`mod` はゼロ除算と `INT_MIN / -1` で abort。float は IEEE 挙動（`/ 0` は `inf`/`nan`）、`mod` は `frem`/`fmod`。float→int キャストは飽和（NaN→0、範囲外 clamp、切り捨て）
- 浮動小数表示: `to-str` / `print` / `println` は最短往復 `%g` フォーマッタ（f64 は精度 1..17、f32 は 1..9 を試して `strtod`/`strtof` で往復一致を確認）を共有する。`123456.789` や `3.14` は保存され、NaN は `nan`、±inf は `inf`/`-inf`、負のゼロは `-0`、指数は `%g` 形式（例 `1e+20`）
- ジェネリクス: trait bound は呼び出しサイトで `impls` を検査し、欠落は `MissingImpl`。未使用のジェネリック関数本体は単相化されるまで型検査されず、具体的型引数の置換後に再検査・具体型を再検証する（C++ テンプレート的）。単相化は型引数のネスト深さ 16 とインスタンス数 128 が上限（`GenericInstantiationLimit`）、キャッシュキーとインジェクティブなマングリングは決定的
- 実行時チェック: 配列 `aget` / `aset!` は定数整数リテラル index の OOB をコンパイル時 `ArrayIndexOutOfBounds` で拒否し、動的 index は実行時境界検査で違反時に abort。整数 `/` / `mod` はゼロ除算と `INT_MIN / -1` で abort。float→int キャストは飽和（NaN は 0、範囲外 clamp、切り捨て）。`rc-deref` は null Rc で `risp runtime error: rc-deref on null Rc` を出して abort。`str` は実行時 NUL 終端のため `\0` は不可

### 構文

予約語・関数定義スタイルはLispに寄せる。型注釈は `name: type` 形式（Rust風）。

```lisp
;; コメントは ; から行末

;; 関数定義
(defn add [x: i32, y: i32] -> i32
  (+ x y))

;; トップレベル定数
(def PI: f64 3.14159)

;; ローカル束縛（複数束縛OK）
(let [x: i32 10, y: i32 20]
  (+ x y))

;; 可変代入（ローカル / 仮引数のみ。`def` 定数には不可）
(set! x (+ x 1))

;; ループ
(while (< i n)
  (do
    (set! acc (+ acc i))
    (set! i (+ i 1))))

(loop
  (if done (break) (set! i (+ i 1))))

;; 固定長配列（関数の引数・戻り値も可。値渡しでコピー）
(defn sum3 [a: (Array i32 3)] -> i32
  (+ (aget a 0) (+ (aget a 1) (aget a 2))))

(let [a: (Array i32 3) (array i32 1 2 3)]
  (do
    (aset! a 0 10)
    (+ (sum3 a) (alen a))))

;; 構造体（フィールドに str も可）
(struct Point [x: i32, y: i32])
(let [p: Point (Point 3 4)]
  (+ (field p x) (field (borrow p) y)))

;; 一意ヒープ Box（関数へムーブ可）
(let [b: (Box i32) (box 42)]
  (unbox b))

;; enum のペイロード構文
;; - 省略形: バリアント直後のプリミティブ型キーワードまたは `(` で始まる型
;;   （例: `Some i32` / `Cons (Box List)`）
;; - 明示形: `Variant: Type`（`:` の後ろの型は必須。例: `Just: (Box Point)`）
;;   Named 型は直接置けず Box/Rc/Weak で包む（`A: Point` は BadAdtField エラー）
;; - 省略形では bare 識別子は次の unit variant になる:
;;   `(enum E A Point)` は A と Point の 2 つの unit variant
;; 再帰 enum（Box/Rc/Weak 経由の Named ペイロードは前方参照可。相互再帰も可。直接 Named は不可）
(enum List
  Nil
  Cons (Box List))

;; 明示ペイロード構文（Named は Box/Rc/Weak 経由。前方参照可）
(enum MaybePoint
  Nothing
  Just: (Box Point))
(struct Point [x: i32, y: i32])

;; Vec（一意所有。要素は i32/i64/f32/f64/bool/str/Named/(Box T)/(Rc T)/(Weak T)/(Vec T)）
(let [v: (Vec i32) (vec i32)]
  (do
    (vpush! v 1)
    (vpush! v 2)
    (let [last: i32 (vpop! v)]
      (+ last (vget v 0)))))

;; Rc / Weak
(let [a: (Rc i32) (rc 1)]
  (let [w: (Weak i32) (downgrade a)]
    (rc-is-null (upgrade w))))

;; to-str / rc-deref / set-field!（rc-deref の Named と to-str の結果は所有値）
(let [p: Point (Point 1 2)
      rp: (Rc Point) (rc (Point 3 4))]
  (do
    (set-field! p x 10)
    (let [s: str (to-str 42)]
      (+ (field (rc-deref rp) x) (str-len s)))))

;; 列挙型 + パターンマッチ（網羅必須。unit / 単一ペイロード）
(enum Opt
  None
  Some i32)
(match o
  (None 0)
  (Some n n))

;; trait / impl（静的ディスパッチ。メソッド名は trait 間でグローバルに一意）
(trait Show
  (show [self] -> str))
(impl Show for i32
  (show [self] -> str
    "i32"))
(println (show 1))

;; ジェネリクス（型パラメータは値パラメータの前の `[]`。単相化）
(defn id [T] [x: T] -> T x)
(defn print-show [T: Show] [x: T] -> unit
  (println (show x)))
(print-show (id 1))

;; 構文マクロ（型検査前に展開。テンプレートが導入する let/match 束縛は gensym で衛生化。
;; 自由識別子は呼び出し側で解決。仮引数は展開済み引数へ置換される）
(defmacro when [cond body]
  (if cond body (do)))
(when true (println "ok"))

;; モジュール（1ファイル = 1モジュール。任意の先頭 `(module name)`。name は `[A-Za-z_][A-Za-z0-9_-]*` の単一セグメント）
;; math.rsp:
;;   (module math)
;;   (defn add [x: i32, y: i32] -> i32 (+ x y))
(import math)
(math/add 2 3)

;; 再エクスポート（resolve 時のエイリアス。canonical 定義は元の `mod/item` のまま）
;; (reexport math)            ; math の全 export を現在の名前空間へ（例: math/add）
;; (reexport math/add)        ; add を現在の名前空間へ
;; (reexport math/add as sum) ; sum として現在の名前空間へ
;; エントリファイルでは接頭辞なしの bare 名になる:
;;   (reexport math) / (reexport math/add as sum) → (add 2 3) / (sum 2 3)
;; `(reexport math as m)` のようなモジュール単位の別名は未対応（フラット名前空間）
(reexport math)
(add 2 3)

;; 条件分岐
(if (< x 0) (- x) x)

;; 数値キャスト
(as i64 x)
(as f64 n)

;; 逐次実行
(do
  (println "hello")
  (+ 1 2))

;; エントリポイント
(defn main [] -> i32
  (do
    (println "Hello, Risp!")
    0))
```

#### 字句要素

- 行コメント: `;` から行末まで
- 数値リテラル: `42`, `42i64`, `3.14`, `3.14f32`
- 文字列リテラル: `"hello"`（エスケープ: `\n` `\t` `\r` `\\` `\"`。実行時 NUL 終端のため `\0` は不可）
- 真偽値: `true`, `false`
- 識別子: 英字 / `_` / 演算子文字で開始。継続に `/` を含める（修飾名 `math/add` は1トークン）
- 記号: `( ) [ ] : , ->`

#### 引数リスト・束縛リストは `[]`

Clojure風に、関数の仮引数と `let` の束縛は角括弧で囲む。

#### 型注釈

- 関数の引数・戻り値: **必須**
- `def` / `let`: **必須**（型推論は未実装。型注釈必須）

### 組み込み演算子・関数

| カテゴリ | トークン |
|---|---|
| 算術 | `+` `-` `*` `/` `mod`（`+`/`*`/`-` は n 項可。`(- x)` は単項マイナス。`/` `mod` は2項） |
| 比較 | `<` `<=` `>` `>=` `=` `!=` |
| 論理 | `and` `or` `not`（`and` / `or` は短絡評価） |
| キャスト | `(as T e)`（数値型間） |
| 代入 | `(set! name value)`（ローカル / 仮引数。型は Unit）/ `(set-field! base field value)`（ローカル struct プレースのフィールド更新。field は bare ident のリテラル。型は Unit） |
| ループ | `(while cond body)` / `(loop body)` / `(break)`（値は Unit） |
| 配列 | `(array T ...)` / `aget` / `aset!` / `alen`（`(Array T N)` は関数・trait/impl・ジェネリクスの引数/戻り値可。値渡しでコピー。`extern "C"` / ADT / `Box` / `Rc` / `Weak` / `Vec` の要素型は不可） |
| ADT | `(struct Name [f: T ...])` / `(enum Name V ...)`（省略形 `V T` と明示形 `V: T`。`(enum E A Point)` は unit variant 2 つ）/ `(field e f)` / `(match e ...)`（`str` / `Box` / `Rc` / `Weak` / `Vec` 可。Named は直接置けず `Box`/`Rc`/`Weak` 経由） |
| Box | `(box e)` / `(unbox e)`（一意ヒープ。`(Box T)`） |
| Vec | `(vec T)` / `vpush!` / `vpop!` / `vget` / `vget-ref` / `vlen`（要素は `i32` / `i64` / `f32` / `f64` / `bool` / `str` / `Named` / `(Box T)` / `(Rc T)` / `(Weak T)` / `(Vec T)`。`Box`/`Rc`/`Weak` の内側は payload-safe な型（数値/`bool`/`str`/`Named`/`Box`/`Rc`/`Vec`）のみで、`unit`/`Array`/`Ref`/ネスト `Weak` は不可。ムーブ型。`vget` は Copy 要素専用、`vpop!` は所有権移転（空 pop は実行時 abort）、`vget-ref` はローカル `Vec<Named>` の要素を `(Ref Named)` で借用） |
| Rc / Weak | `(rc e)` / `rc-clone` / `rc-deref` / `downgrade` / `upgrade` / `rc-is-null` |
| 所有権 | `(borrow x)`（ローカル `Named` `Var` のみ）→ `(Ref Named)`（表示は `&T`。関数引数可・戻り値/ADT フィールド/グローバル不可、ムーブ不可）。ムーブ後の再利用は型エラー |
| trait | `(trait Name (method [self ...] -> T)*)` / `(impl Name for T ...)`（静的ディスパッチ。先頭引数は bare `self` 可） |
| ジェネリクス | `(defn f [T] [x: T] -> T ...)` / `(defn f [T: Trait] [x: T] -> ...)`（呼び出し時に単相化。struct/enum は未対応） |
| マクロ | `(defmacro name [params] template)`（型検査前に展開。テンプレート導入の `let`/`match` 束縛は衛生化、自由識別子は呼び出し側解決。重複引数・名前衝突・arity・再帰展開深さを検証） |
| モジュール | `(module name)` / `(import name)` / `(reexport target [as alias])`（`name.rsp` を importer ディレクトリ → エントリのディレクトリ → `-I/--include` の指定順 → `RISP_PATH` の順で検索し最初のヒットを読込。name は `[A-Za-z_][A-Za-z0-9_-]*` の単一セグメントでパス区切りや `.` は不可。定義は `name/` 接頭辞。再エクスポートは `(reexport mod)` / `(reexport mod/item)` / `(reexport mod/item as alias)` の 3 形式で、`目標mod/alias`（エントリ・REPL では bare alias）から canonical な `origmod/item` へのエイリアスを resolve 時に張る。定義は複製せず、参照・型・trait bound・impl の trait/for 型・match variant・マクロテンプレートをローカル束縛による shadow を考慮して書き換える。exports は自モジュールのトップレベルグローバル（Function / GenericFunction / Const / Extern / Struct / Enum 型+variant / Trait / DefMacro）と再エクスポート alias で、推移的な連鎖と未ロードモジュールの暗黙ロードに対応。自身/循環参照・未知 item・既存定義/別再エクスポートとの alias 衝突・予約名の alias・`(reexport mod as alias)` はエラー。REPL でも import/reexport 可） |
| FFI | `(extern "C" name [params] -> ret)`（プリミティブ / `str`。`str` は C 文字列に変換。配列・ADT は不可） |
| 文字列 | `str-concat` / `str-len` / `to-str`（`str` は Rc。`to-str` は `i32`/`i64`/`f32`/`f64`/`bool`/`str` を所有 `str` に変換） |
| I/O | `print` `println`（`str` / 整数 / 浮動小数 / `bool`。浮動小数は往復可能な最短 `%g` 表現） |

比較は `<` `<=` `>` `>=` が同型の数値のみ（`bool` は `BadOperand`）、`=` / `!=` が同型の数値・`bool`・`str`（`str` は内容比較）。struct/enum/unit の等価比較と `str` の順序比較は拒否される。

整数リテラルはコンパイル時に範囲検査され（i32 は `IntLitOverflow`、i64 範囲外は字句エラー）、実行時の整数 `+`/`-`/`*` は二の補数 wrap、`/`・`mod` はゼロ除算と `INT_MIN / -1` で abort する。float の `/`/`mod` は IEEE/fmod 挙動（0 除算は `inf`/`nan` 等）で、float→int キャストは飽和する（NaN→0、範囲外 clamp、切り捨て）。

`to-str` は `i32`/`i64`/`f32`/`f64`/`bool`/`str` を所有 `str` に変換し、それ以外は `BadOperand` で拒否する。`to-str` / `print` / `println` の浮動小数は最短往復 `%g` フォーマッタ（f64 は精度 1..17、f32 は 1..9、`strtod`/`strtof` で往復確認）を共有し、`123456.789`・`3.14` を保存、NaN を `nan`、±inf を `inf`/`-inf`、`-0` を `-0`、指数を `%g` 形式（例 `1e+20`）で表示する。

ジェネリクスの trait bound は呼び出しサイトで検査され（欠落は `MissingImpl`）、未使用のジェネリック関数本体は単相化後の具体置換時に型検査・型解決される。単相化は型引数のネスト深さ 16・インスタンス数 128 が上限。モジュールの import/reexport は `SourceMap` により、import 先の parse/resolve/typeck/macro エラーも実ファイルパス・行・キャレットで表示する。

### 評価戦略

正格評価（applicative order）。ただし `and` / `or` は短絡する（左が決まれば右を評価しない）。

自己末尾再帰は codegen でループに変換される（TCO）。末尾でない再帰や相互再帰は通常の呼び出しのまま。

## コンパイラパイプライン

```
.rsp
  → Lexer
  → Parser (S式; 式/型のネストは最大 64)
  → AST
  → Resolve (import / module 接頭辞マージ / reexport エイリアス / SourceMap span shift)
  → MacroExpand (defmacro)
  → TypeChecker
  → LLVM IR (inkwell)
  → object file
  → 実行可能バイナリ (cc でリンク)
```

`src/builtins.rs` は組み込み呼び出し形式（`+` や `println` など）の単一情報源で、名前・arity・operand 種別・LLVM lowering を定義する。typeck / codegen / macroexpand が同じ表を参照し、特殊形式は `SPECIAL_FORMS` に列挙して parser/AST で処理する。

`src/sourcemap.rs` はエントリと import モジュールのソースを 1 バイトのギャップ付き仮想グローバルオフセットで管理する。resolve が import モジュールを登録してマージした AST の全 span を shift し、macroexpand/typeck を含む診断が `render_in_map` で実ファイルのパス・行・キャレットを表示する。resolve 時刻のエラーは `InModule`/`Frontend` でも元ファイル/ソースを保持する。

## CLI

ビルド済みバイナリ (`./target/debug/risp` または `cargo install --path .` 後の `risp`):

```sh
risp build hello.rsp        # ./hello を生成（-o で出力先指定）
risp run   hello.rsp        # 一時ディレクトリにビルドして実行し、後始末する
risp emit-llvm hello.rsp    # LLVM IR を stdout に出力
risp emit-ast  hello.rsp    # AST を dump（デバッグ用）
risp repl                   # 対話 REPL（worker 隔離 LLVM JIT）

# モジュール検索ディレクトリ（グローバルオプション、繰り返し可）
risp -I lib build main.rsp
risp build -I lib -I vendor main.rsp
RISP_PATH=lib:vendor risp build main.rsp
```

`build` の既定出力はカレントディレクトリの `<input-stem>`（`-o`/`--output` で上書き、成功時は一時 `<output>.o` を削除）。`run` は一意な一時ディレクトリにビルドして実行し、成功・失敗・クラッシュのいずれでも一時ディレクトリを削除して cwd に実行ファイルを残さない。通常の子プロセス終了コードはそのまま伝播し、Unix のシグナル終了は `error: process killed by signal SIGxxx (N)` を stderr に出して `128 + signal` で終了する。子プロセスの stderr は保持される。

`-I/--include <DIR>` は全サブコマンドで使えるグローバルオプション（`risp -I lib build main.rsp` と `risp build -I lib main.rsp` の両方の位置に対応）。`(import name)` は 1) importer のディレクトリ、2) エントリファイルのディレクトリ、3) `-I` の指定順、4) `RISP_PATH` の指定順（プラットフォームのパス区切りで分割、空要素は無視）で `name.rsp` を探し、最初に見つかったものだけを読む。`(reexport mod/item)` 等が未ロードのモジュールを参照した場合も同じ探索順で暗黙ロードする。相対パスはカレントディレクトリ基準。複数ディレクトリに同名モジュールがあってもマージはしない。`SourceMap` により import 先の parse/resolve/typeck/macro エラーは実ファイルパス・行・キャレットで表示される。

開発中は `cargo risp` エイリアス（`.cargo/config.toml` で定義）が便利:

```sh
cargo risp run examples/hello.rsp
cargo risp emit-llvm examples/hello.rsp
cargo risp repl
```

### REPL

```text
risp> (defn add [x: i32, y: i32] -> i32 (+ x y))
; ok
risp> (add 1 2)
3
risp> :quit
```

- コマンド: `:help` / `:h`、`:quit` / `:q` / `:exit`、`:clear`（蓄積定義を破棄）、`:defs`（定義ソース一覧）
- `defn` / `def` / `defmacro` / `struct` / `enum` / `extern` / `trait` / `impl` / `import` / `reexport` / `module` はセッションに蓄積される。定義判定は入力を字句解析し、先頭トークンの `(` の直後が定義ヘッド（`defn`/`def`/`defmacro`/`struct`/`enum`/`extern`/`trait`/`impl`/`import`/`reexport`/`module`）の場合のみ定義として扱う（`(defnx)` のような式は式として評価）。再定義はキー単位の last-wins で、`defn`/`def`/`defmacro`/`struct`/`enum`/`extern`/`trait`/`impl`/`import`/`reexport`/`module` などの試行が parse/resolve/macroexpand/typeck を通過したときだけ置き換え、失敗時は旧定義を保持する（トランザクション）
- `(import name)` はカレントディレクトリ、`-I/--include`、`RISP_PATH` の順で `name.rsp` を解決して読み込み、以降の式・定義から `name/f` として利用できる。`(reexport …)` も同じ探索順で対象モジュールを解決し、エントリ同様に bare な alias（`(reexport lib/foo as bar)` → `(bar ...)`）として以降の式・定義から利用できる。`(module …)` は除去される。import 先の parse/resolve/typeck/macro エラーはモジュールの実パス・行・キャレットで表示される
- それ以外の式は JIT 評価する。まず非表示ラッパー `(defn <fresh> [] -> i32 (do <expr> 0))` で型検査し、`println` 可能な値なら `(do (println <expr>) 0)` を実行して結果を表示する。unit や非表示型（集約・`Vec`/`Box`/`Rc` など）は副作用のみ実行して結果を表示しない。診断は式・定義・入力セグメントの `SourceMap` でユーザー入力位置にマップされ、合成ラッパー名 `repl-main` は表示されない
- 本番の `risp repl` は各式を worker サブプロセス（環境変数 `RISP_REPL_WORKER=1`、`RISP_REPL_WORKER_FN=<fresh-fn>`、stdin に完全な定義+ラッパーソース）で実行する。JIT/ランタイムの異常終了やシグナルは worker 内で起きるため親セッションは生存し続け、親は stdout を事前 flush、worker は JIT 呼び出し後および runtime abort 前に `fflush(NULL)` するのでクラッシュ前の出力も失われない。シグナル終了は `error: evaluation aborted (signal N: SIGxxx)` として報告される
- 括弧は閉じるまで複数行入力可。文字列リテラルと `;` 行コメントを無視し、`(`/`)` と `[`/`]` をスタックで対応付けて数える（不一致・余剰閉じはエラー）。コメント/空白だけの入力は評価しない。末尾コメント付きの式（例 `(+ 1 2) ; (`）も動作する。EOF 時に未完了の式が残っていればエラーとして報告する（黙って破棄しない）

## エラー表示

字句・構文・型・マクロエラーは、ソースの行・列とキャレットで表示される。行・列は UTF-8 の文字数基準で、複数行スパンのキャレットは先頭行の末尾までに収まる。EOF エラーは最終行の末尾位置に表示される。診断は `SourceMap` の仮想グローバルオフセットを用い、import したモジュール内の parse/resolve/typeck/macro エラーもその実ファイルパス・行・キャレットで表示される（エントリファイルは offset 0 のまま）。import 循環（自己 import・reexport 自己循環を含む）も、原因となった `(import …)` / `(reexport …)` 宣言位置のファイル・行・列・キャレットで表示される:

```
error: undefined variable "missing"
 --> examples/foo.rsp:3:14
  |
3 |     (println missing)
  |              ^^^^^^^
```

## テスト

```sh
cargo test                           # unit 184 + 統合 63 テスト
cargo test --test examples           # e2e のみ（examples/*.rsp をビルド・実行・出力検証）
cargo test --test repl               # piped REPL（worker 隔離・再定義・SourceMap 含む）
cargo test --test modules            # モジュール解決・検索パス・再エクスポート・import 先診断
cargo test --test runtime_checks     # 配列/Vec 境界・除算/オーバーフロー・rc-deref・run の一時出力/終了コード/シグナル/コンパイル失敗時の後始末
cargo test --test determinism        # risp emit-llvm の決定性
```

e2e テストは各 `examples/*.rsp` 先頭の `;;!` ヘッダで期待値を宣言する:

```lisp
;;! stdout: Hello, Risp!
;;! exit: 0
```

`;;! stdout:` を宣言した例は、出力行の順序と行数が完全一致する必要がある。不正な `exit:` / `error_at:` ヘッダはテスト失敗になる。e2e の一時ディレクトリはテストごとに一意な名前で作成し、終了時に削除する（並列実行可能）。

エラー診断は `examples/errors/*.rsp` で確認できる（コンパイルが失敗し、指定の行・列に診断が出ることを検証）:

```lisp
;;! error_at: 7:14
;;! error_contains: undefined variable
```

`tests/determinism.rs` は `risp emit-llvm` を複数回実行し、LLVM IR がバイト一致することを確認する。`tests/modules.rs` は import 先の typeck/macro エラーと import 循環・自己 import の位置（ファイル・行・列・キャレット）を、`tests/repl.rs` は import 先エラーを実モジュールパスが指すことを検証する。`tests/runtime_checks.rs` は `risp run` が一時成果物を残さないこと・終了コード伝播・シグナル診断を検証する。

## 実装方針

- パーサ: 手書き（S式は単純なので外部クレート不要）
- LLVMバインディング: [`inkwell`](https://github.com/TheDan64/inkwell)
- CLI: `clap`

## 開発環境

Nix flake 同梱。LLVM 18 と Rust toolchain（rust-analyzer 含む）が入る。

```sh
nix develop          # devShellに入る
direnv allow         # direnv 利用時
cargo build          # コンパイラをビルド
cargo run -- run examples/hello.rsp
```

## ロードマップ

### Phase 1 — MVP ✅
- [x] Lexer / Parser
- [x] AST 定義
- [x] 型検査（プリミティブのみ）
- [x] LLVM IR 生成
- [x] `defn` / `def` / `let` / `if` / `do`
- [x] 算術・比較・論理演算
- [x] `println` (str)
- [x] ネイティブバイナリ出力
- [x] Hello World が動く

### Phase 2 — 短期改善
- [x] 比較演算子の型伝播バグ修正（i64/floatでも動くように）
- [x] ASTに型情報を埋め込む構造へリファクタ（`Expr.ty`）
- [x] エラー報告（行・列・ソース表示・キャレット）
- [x] e2e テスト（`examples/` を実行して期待出力と比較）

### Phase 3 — 言語機能
- [x] 動的 String（Rc ランタイム）
- [x] struct / enum（フィールド・ペイロードはプリミティブ / `str`）
- [x] パターンマッチ（match：unit / 単一ペイロード、網羅必須）
- [x] while / loop / break

### Phase 4 — 抽象化
- [x] trait / impl（静的ディスパッチ。メソッド名は trait 間で一意）
- [x] ジェネリクス（`defn` の単相化。型パラメータ + trait bound、呼び出しサイト検査・単相化上限）
- [x] マクロ（`defmacro`。導入する `let`/`match` 束縛を衛生化した構文置換）
- [x] REPL（inkwell::execution_engine で JIT。worker 隔離・再定義・SourceMap 診断対応）
- [x] モジュール（`(module name)` / `(import name)` / 修飾名 `mod/f` / 再エクスポート / 検索パス）

### Phase 5 — Nice to have
- [x] 所有権・借用検査（Named / Box / Vec ムーブ + take-on-move codegen。`(borrow)` / Ref 引数。戻り値・ADT への Ref は禁止）
- [x] `emit_drop` 一般化・ADT の `str` / `Box`・再帰 enum・本物の `(Ref T)`（表示は `&T`）ポインタ
- [x] `(Rc T)` / `(Weak T)` / `(Vec T)`（ランタイム `risp_rc_*` / generic `risp_vec_*`。Vec 要素は数値・`bool`・`str`・`Rc`/`Weak` に加え `Named`/`Box`/`Vec` と `vpop!`/`vget-ref` に対応）
- [x] FFI（`(extern "C" …)`）
- [x] 名前・型検証の強化（予約名・unit 値位置・重複引数・前方参照・`main` シグネチャ）
- [x] 実行時安全性（配列境界・除算オーバーフロー・飽和キャスト）
- [x] `Vec` の要素型拡張（`i32` / `i64` / `f32` / `f64` / `bool` / `str` / `Named` / `(Box T)` / `(Rc T)` / `(Weak T)` / `(Vec T)`。`Box`/`Rc`/`Weak` の内側は payload-safe な型のみ。ムーブ要素向けに `vpop!` / `vget-ref` を追加、`vget` は Copy 要素専用、借用中の `vpush!`/`vpop!` は拒否）
- [x] モジュール検索パスの拡張（`-I/--include` / `RISP_PATH`、REPL import 対応）
- [x] 再エクスポート（`(reexport mod)` / `(reexport mod/item)` / `(reexport mod/item as alias)`。resolve 時エイリアスで推移的連鎖・REPL 対応）
- [x] 固定長配列の関数 ABI（`[N x T]` 集約の値渡し・コピー意味論。引数/戻り値・trait/impl・ジェネリクス対応。`extern "C"` / ADT / ラッパー要素は不可）
- [x] 配列のコンパイル時定数 index 境界検査（`ArrayIndexOutOfBounds`）と動的 index の実行時境界チェック
- [x] 比較・数値・表示の整理（`bool` 順序比較拒否、整数 `+`/`-`/`*` の wrap と `/`/`mod` のゼロ・`INT_MIN / -1` abort、float の IEEE/fmod と飽和キャスト、最短往復 `%g` フォーマッタ、`to-str` の対応型限定）
- [x] `Rc` 内容参照 `rc-deref`（Copy/retain/Named 借用、null abort、`RcDerefTemporary`/`RcDerefMovePayload`）と `set-field!`（ローカル struct place 更新、旧値 drop、ルート借用ガード、`Ref`/`Rc` 経由不可）
- [x] 所有権・借用・名前解決の補強（逐次 `let` スコープ、非 place Vec レシーバ/Field base の Move、Vec builtin のルート借用ガード、`vget-ref` の事前トークン発行、ジェネリクス/trait impl のインジェクティブなマングリング）
- [x] 小規模不具合修正（`(def S: str "...")` 定数、`EnumExtraPayload`、ループ本体の破棄 owned 値 drop、式/型ネスト 64 制限、多相再帰の単相化上限）
- [x] 診断の `SourceMap` 化（import 先の parse/resolve/typeck/macro エラーを実ファイルパス・行・キャレットで表示。エントリは不変）
- [x] REPL の worker プロセス隔離・クラッシュ前 flush・トークン境界定義判定・デリミタスタック複数行・last-wins トランザクション再定義・ユーザー入力 `SourceMap` 診断
- [x] `risp run` の一時ディレクトリ出力・全終了経路での後始末・シグナル名付き報告（`128 + signal`）・通常終了コード伝播（`build` の出力仕様は不変）

## ライセンス

MIT
