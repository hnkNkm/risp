# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## プロジェクト概要

Risp (Rust + Lisp) — Rust の型システムを持つ Lisp ライク言語（拡張子 `.rsp`）。コンパイラは Rust + LLVM 18（inkwell）で、本物の ELF/Mach-O バイナリを生成する。README.md に言語仕様・ロードマップが詳しく書かれている。

## 開発環境・コマンド

LLVM 18 が必須。Nix flake 同梱: `nix develop`（または `direnv allow`）で LLVM 18 と `LLVM_SYS_181_PREFIX` がセットされる。

```sh
cargo build
cargo test                        # unit + e2e 全部
cargo test --test examples        # e2e のみ（examples/*.rsp をビルド・実行・検証）
cargo test --test repl            # piped REPL 統合テスト
cargo test --test modules         # モジュール解決・検索パスの統合テスト
cargo test --test runtime_checks  # 配列境界・演算・キャストの実行時検査
cargo test --test determinism     # risp emit-llvm の決定性テスト
cargo test examples_match_expectations       # 単一テスト（名前指定）
cargo test error_examples_match_diagnostics  # エラー診断 e2e のみ

# cargo risp = `cargo run --quiet --` のエイリアス（.cargo/config.toml）
cargo risp run examples/hello.rsp
cargo risp emit-llvm examples/hello.rsp      # LLVM IR を stdout へ
cargo risp emit-ast examples/hello.rsp       # AST dump
cargo risp repl                              # JIT REPL
cargo risp -I lib build main.rsp             # モジュール検索ディレクトリ（グローバル、繰り返し可）
RISP_PATH=lib:vendor cargo risp build main.rsp
```

lint / format: `cargo clippy` / `cargo fmt --check`（既定 rustfmt で整形）。

## アーキテクチャ

パイプライン（`src/main.rs` が接続）:

```
.rsp → Lexer → Parser (S式) → AST → Resolve (module/import/reexport)
     → MacroExpand (defmacro) → TypeCk → Codegen (LLVM IR)
     → object file → cc リンク（runtime/risp_rt.c と）
```

| ステージ | ファイル | 補足 |
|---|---|---|
| Lexer | `src/lexer.rs` | 手書き。`math/add` のような修飾名は1トークン |
| Parser | `src/parser.rs` | 手書き再帰下降。トップレベルは `parse_toplevel`、特殊形式は `parse_expr` で分岐 |
| AST | `src/ast.rs` | `Type` / `ExprKind` / `TopLevel`。関数呼び出し・builtin・struct/enum 構築はすべて `Call` に集約。`Expr.ty` に型検査結果が入る |
| Builtins | `src/builtins.rs` | 組み込み呼び出し形式の単一情報源（`Arity` / `Operands` / `Lowering`）。typeck / codegen / macroexpand が共有。`SPECIAL_FORMS` もここで定義 |
| Resolve | `src/resolve.rs` | `(import name)` は importer ディレクトリ → エントリディレクトリ → `-I/--include` 指定順 → `RISP_PATH` 指定順で `name.rsp` を検索し最初のヒットを読み込み、`name/` 接頭辞でマージ。`name` は `[A-Za-z_][A-Za-z0-9_-]*` の単一セグメントのみ、循環・同名衝突は正規化パスで判定、import先のエラーは元ファイルの位置で表示。`(reexport mod)` / `(reexport mod/item)` / `(reexport mod/item as alias)` は exports（自モジュールのトップレベルグローバル + 再エクスポート alias）から resolve 時エイリアスを張り、参照・型・trait bound・impl の trait/for 型・match variant・マクロテンプレートをローカル束縛の shadow を考慮して書き換える（定義は複製しない）。推移的連鎖・未ロードモジュールの暗黙ロード・衝突/未知 item/予約名/循環/`mod as alias` のエラーに対応。REPL ではカレントディレクトリ基準で同じ検索オプションを使用 |
| MacroExpand | `src/macroexpand.rs` | 型検査前に展開。引数を先に展開し、テンプレート導入の `let`/`match` 束縛を gensym で衛生化（自由識別子は呼び出し側解決）。重複引数・名前衝突・arity・`set!` 対象・展開深さを検証 |
| TypeCk | `src/typeck.rs` | 型検査 + 所有権/借用検査 + 予約名/unit値位置/配列配置/重複引数/前方参照/main シグネチャ/単相化上限の検証。builtin の分岐は `check_call` |
| Codegen | `src/codegen.rs` | 最大のファイル。IR 生成 + drop/retain + TCO。HashMap 走査に依存する IR 生成順（drop 関数本体など）はソートして決定的にする |
| ランタイム | `runtime/risp_rt.{c,h}` | `risp_str_*` / `risp_rc_*` / `risp_vec_*`（型消去 Vec） / `risp_box_*` / 配列境界・算術失敗・飽和キャスト。build.rs が cc でビルドしリンク |
| 診断 | `src/diagnostic.rs` | UTF-8 文字数ベースの行・列・キャレット表示（複数行スパンは先頭行末尾で clamp、EOF は最終行末尾） |
| REPL | `src/repl.rs` | inkwell の JIT。定義蓄積（`import` / `reexport` 含む）・コメント考慮の複数行処理・非表示ラッパーで検証後、表示可能なら `println` ラッパーを実行（不可なら非表示ラッパーで副作用実行）。`import` / `reexport` は `-I`/`RISP_PATH` とカレントディレクトリで解決し、REPL の再エクスポートは bare alias になる |

### メモリ管理（typeck と codegen をまたぐ）

- Copy 型: 数値 / bool / Array / str / Rc / Weak / unit（str/Rc/Weak は使用時 retain）。ムーブ型: `Named`(struct/enum) / `Box` / `Vec` — typeck の `is_move_type` と `Local.moved` フラグで検査
- 固定長配列: LLVM の first-class aggregate `[N x T]` として値渡しする（スタックポインタではない）。要素は `i32` / `i64` / `f32` / `f64` / `bool`。ローカル・引数は entry alloca に集約を load/store し、`let` / `set!` / 引数 / 戻り値は Copy として要素をコピーする（呼び出し先の `aset!` は呼び出し元に影響しない）。`aget` / `aset!` はローカル `Var` なら alloca を直接参照し、それ以外の配列式は集約を一時 entry alloca に materialize してから境界検査・GEP する。`if` / `match` の配列結果は集約 phi、self-TCO は新しい集約引数を引数 alloca へ store する。配列リテラルは `get_undef` + `build_insert_value` で集約値を構築する。通常 / generic（単相化後）/ trait / impl メソッドの引数・戻り値可。`extern "C"` / ADT フィールド・ペイロード / `Box`・`Rc`・`Weak`・`Vec` 要素 / `(borrow ...)` 元 / `main` 戻り値は不可
- `Vec` 要素型は `i32` / `i64` / `f32` / `f64` / `bool` / `str` / `Named` / `(Box T)` / `(Rc T)` / `(Weak T)` / `(Vec T)`（`Box`/`Rc`/`Weak` の内側は数値/`bool`/`str`/`Named`/`Box`/`Rc`/`Vec` の payload-safe な型のみ。`unit`/`Array`/`Ref`/ネスト `Weak` は不可。ジェネリクスの型テンプレートでは型パラメータを含む Vec 要素を拒否し、単相化後の具体型は再度 `resolve_type` で検証する）。`Type::is_vec_elem_allowed` で typeck と ADT フィールド検証を共有（再帰 `(struct Node [children: (Vec Node)])` 可）。codegen は要素の LLVM サイズを `risp_vec_new` に渡し、型付きスロットへ store/load する。`vget` は Copy 要素専用で `str`/`Rc`/`Weak` を retain し（一時 Vec の drop より前）、ムーブ要素（`Named`/`Box`/`Vec`）は `VecGetMoveElem` で `vpop!`/`vget-ref` を案内する。`vpop!` は `risp_vec_pop_ptr` で末尾を縮小し、所有権を移してスロットを zero してから返す（空 pop は実行時 abort、一時 Vec は残要素を drop）。`vget-ref` はローカル `Vec<Named>` のスロットポインタを `(Ref Named)` として返す（load/drop しない）。`Vec` の drop では `needs_drop` な全要素（`Named`/`Box`/`Vec` は再帰 drop 関数経由）を release してから `risp_vec_free_raw` を呼ぶ
- codegen 側の機構: `needs_drop` / `emit_drop` / `emit_retain` / `store_owned` / `load_owned`（Move=take で alloca を zero、Place=観測のみ）。再帰 enum は `emit_drop_fn_bodies` が名前付き drop 関数を生成してコンパイル時再帰を回避
- `(Ref T)`（表示は `&T`、パーサ構文は `(Ref T)` のみ）は関数から返せず、ADT フィールド/グローバルにも置けない（延命禁止の制限付き保証）
- 借用検査は関数ごとの `BorrowCtx` が `(borrow x)` / `(vget-ref v i)` / `rc-deref` の `Named` ペイロードごとにトークン（source と所有数）を発行する。`Ref` ローカルは `let` スコープ終端までトークンを所有し、別 `Ref` へのエイリアスはトークンを共有する。一時 `(borrow x)` / `(vget-ref v i)` / `(field (rc-deref r) f)` は関数引数なら呼び出し検査終了時、式結果として使われないならその式・分岐・ループ本体の終端で即解放する。ソースの move / `set!` / shadow は有効トークンがある間拒否し、ソースがスコープ外に出る `Ref` は `RefOutlivesSource` で拒否する。`vget-ref` はローカル `Var` の `Vec<Named>` のみ可（一時式は `VecGetRefTemporary`、非 `Named` 要素は `BadOperand`）。`rc-deref` は Copy ペイロード（スカラー/`bool`）をコピー、`str`/`(Rc U)` は retain 後に一時 outer Rc を drop、`Named` はローカル `Rc` の `Var` のみ `(Ref Named)` として借用し（非 `Var` は `RcDerefTemporary`、`Box`/`Vec` ペイロードは `RcDerefMovePayload`）、null Rc は `risp_rc_null_fail` で abort する。Vec のルートローカル（`Var` または `Field` 連鎖）が借用中の `vpush!` / `vpop!` は `MutateWhileBorrowed` で拒否する
- `(set-field! base field value)` は特殊形式（`ExprKind::SetField`、field は bare ident リテラルで resolve/macroexpand の変数置換対象外）。base はローカル `Var` または `Var` に根ざす `Field` 連鎖のみ可（一時式は `SetFieldTemporary`）、ルートが `Ref`/`Rc` または base が struct `Named` でない場合は `SetFieldTarget`。base を `Ref` で検査してムーブ済みルートを拒否し、借用中のルートは `MutateWhileBorrowed`、値評価中はルートに借用ガードを張って `set!`/move/shadow/同一ルートへの `set-field!`/`vpush!`/`vpop!` を拒否する（Copy フィールド読み取りは可）。codegen は `emit_field_ptr` → 値評価 → `store_owned`（旧フィールド drop・新値 store）
- 型・名前検証: 予約名（builtin / special form / 型キーワード / `__`・`risp_` 接頭辞）は定義・trait/impl メソッド名で拒否。`unit` は値位置（引数・`let` 束縛・ADT フィールド/ペイロード・ラッパー内側・ジェネリクス型引数・trait impl 対象）で拒否し、戻り値/式結果は可。引数・フィールド・variant の重複を拒否し、struct/enum の前方参照は宣言先行登録の 2 パスで解決。`main` は `[] -> i32` 必須で実際のシグネチャを診断に含める。配列要素型は `Type::is_array_elem_allowed` で検証し、`Box`/`Rc`/`Weak`/`Vec` 内・ADT フィールド/ペイロード・`extern "C"`・`(borrow ...)` 元・`main` 戻り値では拒否する。generic の `(Array T N)` は単相化後の具体型でも配列配置を再検証する（不正要素型は `BadArrayElem`、extern は `BadExternType`）。`Vec` 要素型は `Type::is_vec_elem_allowed` で検証し、generic テンプレートでは型パラメータを含む要素型を拒否、単相化後の引数・戻り値型は `resolve_type` で再検証する
- enum ペイロード構文: 省略形（バリアント直後のプリミティブ型キーワードまたは `(` で始まる型。例: `Some i32` / `Cons (Box List)`）と明示形 `Variant: Type`（`:` の後ろの型は必須）に対応。省略形では bare 識別子が次の unit variant になるため `(enum E A Point)` は A と Point の 2 つの unit variant。Named 型は直接置けず Box/Rc/Weak で包む必要があり、`A: Point` は型検査で `BadAdtField`、`A: (Box Point)` は前方参照も含めて可
- ジェネリクス単相化は型引数のネスト深さ 16・インスタンス数 128 が上限。キャッシュキー `(name, type_args)` と `mangle_mono` は決定的
- `str` は `=`/`!=` の内容比較のみ（`risp_str_eq`）、順序比較は拒否、`\0` エスケープは字句エラー（実行時 NUL 終端のため）。配列アクセスは境界検査、整数の `/`・`mod` はゼロ除算と `INT_MIN / -1` を実行時 abort、float→int キャストは飽和（NaN→0、範囲外 clamp）、`rc-deref` は null Rc で `rc-deref on null Rc` を stderr に出して abort、`to-str` と float 表示は往復可能な最短 `%g` 表現（NaN は `nan`、±inf は `inf`/`-inf`、`-0` 保持）

### 新機能の配線順

lexer（新トークンがあれば）→ parser → ast → typeck（ムーブ型なら `is_move_type` も）→ codegen（ヒープ所有なら drop/retain も）→ 必要なら runtime/risp_rt.c → e2e フィクスチャ追加。組み込み呼び出しの追加・変更は `src/builtins.rs` の表（`Arity` / `Operands` / `Lowering`）を更新し、typeck / codegen の対応分岐と runtime / REPL マッピングを揃える。既存の手書きスタイルに合わせる。

## テスト規約

e2e は `examples/*.rsp`（正常系、1機能1ファイル）と `examples/errors/*.rsp`（診断）で、期待値をファイル先頭の `;;!` ヘッダに書く:

```lisp
;;! stdout: Hello, Risp!      ← 繰り返し可
;;! exit: 0
```

```lisp
;;! error_at: 7:14
;;! error_contains: undefined variable
```

`tests/examples.rs` がこれらを走らせる。`;;! stdout:` を宣言した例は行数・順序も含めて完全一致、`exit:` / `error_at:` の不正ヘッダは失敗になる。一時ディレクトリはテストごとに一意で終了時に削除する。

インライン unit test は lexer / parser / resolve / macroexpand / builtins / typeck / diagnostic / repl にある。統合テストは `tests/examples.rs`（e2e）、`tests/repl.rs`（piped REPL、import/reexport）、`tests/modules.rs`（モジュール診断・検索パス・再エクスポート）、`tests/runtime_checks.rs`（実行時 aborts/安全性）、`tests/determinism.rs`（`risp emit-llvm` のバイト一致）。codegen の HashMap 走査順が IR に出る箇所はソートなどの決定的順序を保つ。

## Git / PR 規約

- コミットは **ユーザーが明示的に依頼したときだけ**
- コミットメッセージ: `<type>: <概要> - <詳細>`（type は feat/fix/refactor/chore/docs/build、概要は日本語60文字以内）
- ブランチは `feat/<name>` 等で切り、Issue 単位の小さい PR にする
- PR 本文の見出し（日本語）: `### 概要` / `### 変更内容` / `### 動作確認` / `### 備考`
