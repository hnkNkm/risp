# Risp

Rustの型システムを持つLispライクなプログラミング言語。LLVM経由でネイティブバイナリにコンパイルされる。

- 言語名: **Risp** (Rust + Lisp)
- 拡張子: **`.rsp`**
- バックエンド: **LLVM** (inkwell)

## ゴール

- S式構文を採用したLisp系言語
- Rust由来の静的型システム（i32 / i64 / f32 / f64 / bool / str など）
- LLVMバックエンドによるネイティブコード生成
- 構文マクロ（`defmacro`。導入する `let`/`match` 束縛は衛生的、テンプレート内の自由識別子は呼び出し側解決）と struct / enum / trait/impl / ジェネリクス単相化は MVP 済み

## 現状（Phase 1: MVP 完了）

最小限「LLVMでネイティブコンパイルして実行できる」ところまで動作。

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
| `(Array T N)` | 固定長配列（要素は `i32` / `i64` / `f32` / `f64` / `bool`。関数・trait/impl メソッド・ジェネリクスの引数/戻り値可。値渡しの Copy で、`let` / `set!` / 引数 / 戻り値は要素をコピーし、呼び出し先の `aset!` は呼び出し元に影響しない。`extern "C"` / ADT フィールド・ペイロード / `Box`・`Rc`・`Weak`・`Vec` の要素型は不可） |
| 名前付き型 | `struct` / `enum`（フィールド・ペイロードは数値 / `bool` / `str` / `Box` / `Rc` / `Weak` / `Vec`）。値渡しでムーブ |
| `(Box T)` | 一意所有のヒープ箱。`(box e)` / `(unbox e)`。ムーブのみ。再帰 ADT 可（`(Box SelfName)`） |
| `(Vec T)` | 一意所有の動的配列。要素は `i32` / `i64` / `f32` / `f64` / `bool` / `str` / `Named` / `(Box T)` / `(Rc T)` / `(Weak T)` / `(Vec T)`（`Box`/`Rc`/`Weak` の内側は payload-safe な型: 数値・`bool`・`str`・`Named`・`Box`・`Rc`・`Vec`。`unit` / `Array` / `Ref` / ネスト `Weak` は不可。`(Vec T)` の要素にジェネリクス型パラメータは不可）。`(vec T)` / `vpush!` / `vpop!` / `vget`（Copy 要素のみ）/ `vget-ref`（ローカル `Vec<Named>` の要素を借用）/ `vlen` |
| `(Rc T)` | 共有所有。`(rc e)` / `(rc-clone e)` / `(rc-deref e)` / `(rc-is-null e)`。ロード時 retain。`rc-deref` は Copy ペイロードをコピー、`str` / `(Rc U)` は retain して返し、`Named` ペイロードはローカル Rc 変数からのみ `(Ref T)` として借用する（`Box` / `Vec` ペイロードは `RcDerefMovePayload`、一時 Named は `RcDerefTemporary`、null Rc は実行時 abort） |
| `(Weak T)` | 弱参照。`(downgrade rc)` / `(upgrade w)`（死んでいれば null Rc） |
| `(Ref T)`（表示は `&T`） | 共有借用。パーサが受け付けるのは `(Ref T)` のみで、`&T` は表示専用。LLVM 上は `T` へのポインタ。`(borrow x)`（ローカル変数）で生成。関数引数可 |

### メモリ管理

- 数値・`bool`・固定長配列・`str` / `(Rc T)` / `(Weak T)`（共有）・`unit` は **Copy**（使用してもムーブしない。`str`/`Rc`/`Weak` は retain）。固定長配列は LLVM の first-class aggregate `[N x T]` として値渡しされ、`let` / `set!` / 関数引数 / 戻り値で要素がコピーされる（参照を共有しない）
- `struct` / `enum`（`Named`）、`(Box T)`、`(Vec T)` は **ムーブ**（消費時に alloca を zero し、スコープ終端 drop と二重解放しない）
- `(set! x v)` は旧値を drop して再束縛（ムーブ済みフラグもクリア）
- `(set-field! base field value)` はローカル struct プレース（`Var` / そこに根ざす `Field` 連鎖）のフィールドを更新し、ムーブ/drop 対象の旧値は drop、新値を所有権ごと格納する。base が一時式なら `SetFieldTemporary`、`Ref` / `Rc` や非 struct が対象なら `SetFieldTarget`。借用中のルートは `MutateWhileBorrowed` で拒否し、値を評価する間はルートを借用ガードして `set!` / move / shadow / 同一ルートへの `set-field!` / `vpush!` / `vpop!` を拒否する（Copy フィールドの読み取りは可）
- `(rc-deref e)` は `(Rc T)` のペイロードを読む。Copy スカラー/`bool` はコピー、`str` / `(Rc U)` は inner を retain してから一時 outer Rc を drop、`Named` はローカル `Rc` 変数（厳密に `Var`）からのみ `(Ref Named)` として借用トークンを発行する。`Box` / `Vec` ペイロードはムーブせず `RcDerefMovePayload` で拒否。null Rc は `risp_rc_null_fail` で `rc-deref on null Rc` を出して abort
- `(borrow x)` で共有借用 `(Ref T)`（表示は `&T`、ムーブしない）。`(field e f)` はローカル/`(Ref T)` を GEP。関数引数に `(Ref T)` 可。一時的な `(borrow x)` はその式・呼び出しの間だけ有効で、`let` 束縛した `(Ref T)` はスコープ終端まで借用を保持する（エイリアスは同じ借用トークンを共有）
- `(vget-ref v i)` はローカル `Vec<Named>` の要素を `(Ref Named)` としてその場で借用し、`v` に同じ借用トークンを発行する（一時式や非 `Named` 要素は拒否）。借用中は `vlen` などの読み取りは可、再確保/縮小を伴う `vpush!` / `vpop!` は `MutateWhileBorrowed` で拒否され、`v` のムーブ / `set!` / shadow も既存の借用規則で拒否される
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
- 引数・フィールド・variant の重複名を拒否。struct/enum の型宣言は先に登録されるため、許可されたラッパー経由で後方宣言の型を参照できる（前方参照）
- enum ペイロードは省略形（プリミティブ型キーワード / `(` で始まるラッパー型）と明示形 `Variant: Type` に対応。bare Named 型は直接置けず Box/Rc/Weak で包む必要があり、`A: Point` は `ADT field/payload type` エラーになる。省略形で bare 識別子は次 variant 扱いのため `(enum E A Point)` は 2 つの unit variant
- `main` は `[] -> i32` 必須。違反時は実際のシグネチャを含む診断を出す
- ジェネリクスの単相化は型引数のネスト深さ 16 とインスタンス数 128 を上限とし、キャッシュキーとマングリングは決定的
- 実行時チェック: 配列 `aget` / `aset!` は境界検査で違反時に abort、整数の `/` / `mod` はゼロ除算と `INT_MIN / -1` オーバーフローで abort、float→int キャストは飽和（NaN は 0、範囲外は clamp、それ以外は切り捨て）、`rc-deref` は null Rc で `risp runtime error: rc-deref on null Rc` を出して abort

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
;; 再帰 enum（ペイロードの Named は前方参照可）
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
- `def` / `let`: **必須**（型推論はMVPでは入れない。後で拡張）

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
| 所有権 | `(borrow x)` → `(Ref T)`（表示は `&T`。関数引数可・戻り値不可）。ムーブ後の再利用は型エラー |
| trait | `(trait Name (method [self ...] -> T)*)` / `(impl Name for T ...)`（静的ディスパッチ。先頭引数は bare `self` 可） |
| ジェネリクス | `(defn f [T] [x: T] -> T ...)` / `(defn f [T: Trait] [x: T] -> ...)`（呼び出し時に単相化。struct/enum は未対応） |
| マクロ | `(defmacro name [params] template)`（型検査前に展開。テンプレート導入の `let`/`match` 束縛は衛生化、自由識別子は呼び出し側解決。重複引数・名前衝突・arity・再帰展開深さを検証） |
| モジュール | `(module name)` / `(import name)` / `(reexport target [as alias])`（`name.rsp` を importer ディレクトリ → エントリのディレクトリ → `-I/--include` の指定順 → `RISP_PATH` の順で検索し最初のヒットを読込。name は `[A-Za-z_][A-Za-z0-9_-]*` の単一セグメントでパス区切りや `.` は不可。定義は `name/` 接頭辞。再エクスポートは `(reexport mod)` / `(reexport mod/item)` / `(reexport mod/item as alias)` の 3 形式で、`目標mod/alias`（エントリ・REPL では bare alias）から canonical な `origmod/item` へのエイリアスを resolve 時に張る。定義は複製せず、参照・型・trait bound・impl の trait/for 型・match variant・マクロテンプレートをローカル束縛による shadow を考慮して書き換える。exports は自モジュールのトップレベルグローバル（Function / GenericFunction / Const / Extern / Struct / Enum 型+variant / Trait / DefMacro）と再エクスポート alias で、推移的な連鎖と未ロードモジュールの暗黙ロードに対応。自身/循環参照・未知 item・既存定義/別再エクスポートとの alias 衝突・予約名の alias・`(reexport mod as alias)` はエラー。REPL でも import/reexport 可） |
| FFI | `(extern "C" name [params] -> ret)`（プリミティブ / `str`。`str` は C 文字列に変換。配列・ADT は不可） |
| 文字列 | `str-concat` / `str-len` / `to-str`（`str` は Rc。`to-str` は `i32`/`i64`/`f32`/`f64`/`bool`/`str` を所有 `str` に変換） |
| I/O | `print` `println`（`str` / 整数 / 浮動小数 / `bool`。浮動小数は往復可能な最短 `%g` 表現） |

`str` の比較は `=` / `!=` のみ内容比較できる。`<` などの順序比較は拒否される。

### 評価戦略

正格評価（applicative order）。ただし `and` / `or` は短絡する（左が決まれば右を評価しない）。

自己末尾再帰は codegen でループに変換される（TCO）。末尾でない再帰や相互再帰は通常の呼び出しのまま。

## コンパイラパイプライン

```
.rsp
  → Lexer
  → Parser (S式)
  → AST
  → Resolve (import / module 接頭辞マージ / reexport エイリアス)
  → MacroExpand (defmacro)
  → TypeChecker
  → LLVM IR (inkwell)
  → object file
  → 実行可能バイナリ (cc でリンク)
```

`src/builtins.rs` は組み込み呼び出し形式（`+` や `println` など）の単一情報源で、名前・arity・operand 種別・LLVM lowering を定義する。typeck / codegen / macroexpand が同じ表を参照し、特殊形式は `SPECIAL_FORMS` に列挙して parser/AST で処理する。

## CLI

ビルド済みバイナリ (`./target/debug/risp` または `cargo install --path .` 後の `risp`):

```sh
risp build hello.rsp        # ./hello を生成
risp run   hello.rsp        # ビルドして実行
risp emit-llvm hello.rsp    # LLVM IR を stdout に出力
risp emit-ast  hello.rsp    # AST を dump（デバッグ用）
risp repl                   # 対話 REPL（LLVM JIT）

# モジュール検索ディレクトリ（グローバルオプション、繰り返し可）
risp -I lib build main.rsp
risp build -I lib -I vendor main.rsp
RISP_PATH=lib:vendor risp build main.rsp
```

`-I/--include <DIR>` は全サブコマンドで使えるグローバルオプション（`risp -I lib build main.rsp` と `risp build -I lib main.rsp` の両方の位置に対応）。`(import name)` は 1) importer のディレクトリ、2) エントリファイルのディレクトリ、3) `-I` の指定順、4) `RISP_PATH` の指定順（プラットフォームのパス区切りで分割、空要素は無視）で `name.rsp` を探し、最初に見つかったものだけを読む。`(reexport mod/item)` 等が未ロードのモジュールを参照した場合も同じ探索順で暗黙ロードする。相対パスはカレントディレクトリ基準。複数ディレクトリに同名モジュールがあってもマージはしない。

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

- `defn` / `def` / `defmacro` / `struct` / `enum` / `extern` / `trait` / `impl` / `import` / `reexport` はセッションに蓄積される（`:clear` で破棄、`:defs` で一覧）。先頭の空行・行コメントは無視して定義を判定する
- `(import name)` はカレントディレクトリ、`-I/--include`、`RISP_PATH` の順で `name.rsp` を解決して読み込み、以降の式・定義から `name/f` として利用できる。`(reexport …)` も同じ探索順で対象モジュールを解決し、エントリ同様に bare な alias（`(reexport lib/foo as bar)` → `(bar ...)`）として以降の式・定義から利用できる。`(module …)` は従来どおり除去される
- それ以外の式は JIT 評価する。まず非表示ラッパー `(defn ... (do <expr> 0))` で型検査し、`println` 可能な値なら結果を表示する。unit や非表示型（集約・`Vec`/`Box` など）は副作用のみ実行して結果を表示しない
- 括弧が閉じるまで複数行入力可。文字列リテラルと `;` 行コメントを無視して括弧を数え、コメント/空白だけの入力は評価しない
- EOF 時に未完了の式が残っていればエラーとして報告する（黙って破棄しない）

## エラー表示

字句・構文・型エラーは、ソースの行・列とキャレットで表示される。行・列は UTF-8 の文字数基準で、複数行スパンのキャレットは先頭行の末尾までに収まる。EOF エラーは最終行の末尾位置に表示される:

```
error: undefined variable "missing"
 --> examples/foo.rsp:3:14
  |
3 |     (println missing)
  |              ^^^^^^^
```

## テスト

```sh
cargo test                           # unit + 全統合テスト
cargo test --test examples           # e2e のみ（examples/*.rsp をビルド・実行・出力検証）
cargo test --test repl               # piped REPL の統合テスト
cargo test --test modules            # モジュール解決・検索パスの統合テスト
cargo test --test runtime_checks     # 配列境界・Vec 空 pop・演算・キャストの実行時検査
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

`tests/determinism.rs` は `risp emit-llvm` を複数回実行し、LLVM IR がバイト一致することを確認する。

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
- [x] trait / impl（静的ディスパッチ MVP。メソッド名は trait 間で一意）
- [x] ジェネリクス（`defn` の単相化 MVP。型パラメータ + trait bound）
- [x] マクロ（`defmacro`。導入する `let`/`match` 束縛を衛生化した構文置換 MVP）
- [x] REPL（inkwell::execution_engine でJIT）
- [x] モジュール（`(import name)` / 修飾名 `mod/f` MVP）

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

## ライセンス

MIT
