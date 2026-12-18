# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## プロジェクト概要

Risp (Rust + Lisp) — Rust の型システムを持つ Lisp ライク言語（拡張子 `.rsp`）。コンパイラは Rust + LLVM 18（inkwell）で、本物の ELF/Mach-O バイナリを生成する。README.md に言語仕様・ロードマップが詳しく書かれている。

## 開発環境・コマンド

LLVM 18 が必須。Nix flake 同梱: `nix develop`（または `direnv allow`）で LLVM 18 と `LLVM_SYS_181_PREFIX` がセットされる。

```sh
cargo build
cargo test                        # unit 184 + 統合 63 テスト
cargo test --test examples        # e2e のみ（examples/*.rsp をビルド・実行・検証）
cargo test --test repl            # piped REPL 統合テスト（worker/再定義/SourceMap 含む）
cargo test --test modules         # モジュール診断・検索パス・再エクスポート
cargo test --test runtime_checks  # 実行時 abort/安全性・risp run の一時出力/信号
cargo test --test determinism     # risp emit-llvm の決定性テスト
cargo test examples_match_expectations       # 単一テスト（名前指定）
cargo test error_examples_match_diagnostics  # エラー診断 e2e のみ

# cargo risp = `cargo run --quiet --` のエイリアス（.cargo/config.toml）
cargo risp run examples/hello.rsp
cargo risp emit-llvm examples/hello.rsp      # LLVM IR を stdout へ
cargo risp emit-ast examples/hello.rsp       # AST dump
cargo risp repl                              # 対話 REPL（worker 隔離 JIT）
cargo risp -I lib build main.rsp             # モジュール検索ディレクトリ（グローバル、繰り返し可）
RISP_PATH=lib:vendor cargo risp build main.rsp
```

lint / format: `cargo clippy` / `cargo fmt --check`（既定 rustfmt で整形）。

CLI の出力先: `build` は既定で cwd の `<input-stem>`（`-o` で上書き、成功時は一時 `<output>.o` を削除）。`run` は一意な一時ディレクトリにビルドして実行し、成功・失敗・クラッシュ時に必ず一時ディレクトリを削除する（cwd に成果物を残さない）。通常の子プロセス終了コードは伝播し、Unix のシグナル終了は `error: process killed by signal SIGxxx (N)` を stderr に出して `128 + signal` で終了する。子プロセスの stderr はそのまま表示される。

## アーキテクチャ

パイプライン（`src/main.rs` が接続）:

```
.rsp → Lexer → Parser (S式) → AST → Resolve (module/import/reexport + SourceMap)
     → MacroExpand (defmacro) → TypeCk → Codegen (LLVM IR)
     → object file → cc リンク（runtime/risp_rt.c と）
```

| ステージ | ファイル | 補足 |
|---|---|---|
| Lexer | `src/lexer.rs` | 手書き。`math/add` のような修飾名は1トークン。UTF-8 文字列、数値サフィックス（整数/小数の不一致はエラー） |
| Parser | `src/parser.rs` | 手書き再帰下降。トップレベルは `parse_toplevel`、特殊形式は `parse_expr` で分岐。式/型のネストは最大 64（`nesting is too deep`）。enum 省略形の余剰ペイロードは `EnumExtraPayload` で明示 `Variant: Type` を案内。`set-field!` は特殊形式（field は bare ident リテラル） |
| AST | `src/ast.rs` | `Type` / `ExprKind` / `TopLevel`。関数呼び出し・builtin・struct/enum 構築はすべて `Call` に集約（`set-field!` は `SetField`）。`Expr.ty` に型検査結果が入る |
| Builtins | `src/builtins.rs` | 組み込み呼び出し形式の単一情報源（`Arity` / `Operands` / `Lowering`）。typeck / codegen / macroexpand が共有。`SPECIAL_FORMS` もここで定義（`set-field!` 含む） |
| Resolve | `src/resolve.rs` | `(import name)` は importer ディレクトリ → エントリディレクトリ → `-I/--include` 指定順 → `RISP_PATH` 指定順で `name.rsp` を検索し最初のヒットを読み込み、`name/` 接頭辞でマージ。`name` は `[A-Za-z_][A-Za-z0-9_-]*` の単一セグメントのみ、循環・同名衝突は正規化パスで判定。import 先のソースを `SourceMap` に登録し、マージした全 AST span を仮想オフセットへ shift（parse/resolve/typeck/macro エラーが実ファイル位置になる）。resolve 時のエラーは `InModule`/`Frontend` で元ファイル/ソースを保持し、循環エラー（`ResolveError::Cycle`、自己 import・reexport 自己循環を含む）も宣言 span を持ちファイル・行・列・キャレットで表示される。`(reexport mod)` / `(reexport mod/item)` / `(reexport mod/item as alias)` は exports（自モジュールのトップレベルグローバル + 再エクスポート alias）から resolve 時エイリアスを張り、参照・型・trait bound・impl の trait/for 型・match variant・マクロテンプレートを scope-aware に書き換える（`let` は逐次スコープで、初期化式中の同名は書き換えない）。推移的連鎖・未ロードモジュールの暗黙ロード・衝突/未知 item/予約名/循環/`mod as alias` のエラーに対応し、別名は現在モジュールのグローバルや他 re-export、builtins/special forms/型キーワード/`__`/`risp_` と衝突できない。module 単位の別名 `(reexport mod as alias)` は `UnsupportedModuleAlias` として明示的に未対応。REPL ではカレントディレクトリ基準で同じ検索オプションを使用 |
| SourceMap | `src/sourcemap.rs` | エントリ + import モジュールの仮想グローバルバイトオフセット。ファイル間は 1 バイトのギャップで EOF span の衝突を防ぐ。`add` / `add_at` / `reserve_to` / `locate` / `entry_name` |
| MacroExpand | `src/macroexpand.rs` | 型検査前に展開。引数を先に展開し、テンプレート導入の `let`/`match` 束縛を gensym で衛生化（自由識別子は呼び出し側解決）。重複引数・名前衝突・arity・`set!` 対象・展開深さを検証 |
| TypeCk | `src/typeck.rs` | 型検査 + 比較/整数 overflow/浮動小数規則 + 所有権/借用検査 + 予約名/unit値位置/配列配置/重複引数/前方参照/main シグネチャ/単相化上限の検証。配列の定数リテラル OOB は `ArrayIndexOutOfBounds`、動的 index は codegen で実行時境界検査。`rc-deref`/`set-field!`/Vec レシーバ・ルート借用ガードを検証。`mangle_mono`/`mangle_method` は長さ付き単射エンコード。builtin の分岐は `check_call` |
| Codegen | `src/codegen.rs` | 最大のファイル。IR 生成 + drop/retain + TCO + ループ結果 drop / break 巻き戻し。integer `+/-/*` は LLVM の wrap、`/`/`mod` はゼロ・`INT_MIN / -1` ガード、float は IEEE/frem。`aget`/`aset!` の動的 index 境界検査、`rc-deref` の null チェック、`set-field!` の旧値 drop + 新値 store。HashMap 走査に依存する IR 生成順（drop 関数本体など）はソートして決定的にする |
| ランタイム | `runtime/risp_rt.{c,h}` | `risp_str_*` / `risp_rc_*` / `risp_vec_*`（型消去 Vec） / `risp_box_*` / `risp_i32_to_str`・`risp_i64_to_str`・`risp_f32_to_str`・`risp_f64_to_str` / 配列境界・算術失敗・飽和キャスト / null Rc 失敗。abort 前に `fflush(NULL)`。build.rs が cc でビルドしリンク |
| 診断 | `src/diagnostic.rs` | UTF-8 文字数ベースの行・列・キャレット表示（複数行スパンは先頭行末尾で clamp、EOF は最終行末尾）。`SourceMap` 用の `render_in_map` が仮想オフセットから実ファイル/行/キャレットを復元。import 先エラーと循環エラー（`ResolveError::Cycle`）もファイル・行・列・キャレットで表示 |
| REPL | `src/repl.rs` | 定義蓄積（`import` / `reexport` / `module` 含む）・コマンド（`:help`/`:h`、`:quit`/`:q`/`:exit`、`:clear`、`:defs`）・文字列/コメントを無視する `()`/`[]` デリミタスタック複数行処理・トークン境界の定義判定。各式は worker サブプロセス（`RISP_REPL_WORKER=1`、`RISP_REPL_WORKER_FN=<fn>`、stdin にラップ済みソース）で JIT 実行し、クラッシュ/シグナルを親セッションから隔離。親は stdout を flush、worker は JIT 呼び出し後と runtime abort 前に `fflush(NULL)`。シグナルは `error: evaluation aborted (signal N: SIGxxx)` として継続。再定義はキー単位の last-wins で、試行が失敗すれば旧定義を保持（トランザクション）。非表示ラッパーで検証後、表示可能なら `println` ラッパー、不可なら非表示ラッパーで副作用実行。REPL 診断は入力/定義セグメントの `SourceMap` でユーザー入力位置を指し、`repl-main` を漏らさない。import 先エラーはモジュール実パスで表示 |

### メモリ管理（typeck と codegen をまたぐ）

- Copy 型: 数値 / bool / Array / str / Rc / Weak / unit（str/Rc/Weak は使用時 retain）。ムーブ型: `Named`(struct/enum) / `Box` / `Vec` — typeck の `is_move_type` と `Local.moved` フラグで検査。`let` は逐次スコープ（各初期化子はそれ以前の束縛だけを見る）。resolver/macroexpand/codegen も同じ順序
- 固定長配列: LLVM の first-class aggregate `[N x T]` として値渡しする（スタックポインタではない）。要素は `i32` / `i64` / `f32` / `f64` / `bool`。関数・trait/impl・ジェネリクス（置換後）の引数/戻り値可、`extern "C"` / ADT フィールド・ペイロード / `Box`・`Rc`・`Weak`・`Vec` 要素 / `(borrow ...)` 元 / `main` 戻り値は不可。ローカル・引数は entry alloca に集約を load/store し、`let` / `set!` / 引数 / 戻り値は Copy として要素をコピーする（呼び出し先の `aset!` は呼び出し元に影響しない）。`aget` / `aset!` はローカル `Var` なら alloca を直接参照し、それ以外の配列式は集約を一時 entry alloca に materialize してから境界検査・GEP する。定数整数リテラル index の OOB は typeck で `ArrayIndexOutOfBounds`、動的 index は実行時境界検査で abort。`if` / `match` の配列結果は集約 phi、self-TCO は新しい集約引数を引数 alloca へ store する。配列リテラルは `get_undef` + `build_insert_value` で集約を構築
- `Vec` 要素型は `i32` / `i64` / `f32` / `f64` / `bool` / `str` / `Named` / `(Box T)` / `(Rc T)` / `(Weak T)` / `(Vec T)`（`Box`/`Rc`/`Weak` の内側は数値/`bool`/`str`/`Named`/`Box`/`Rc`/`Vec` の payload-safe な型のみ。`unit`/`Array`/`Ref`/ネスト `Weak` は不可。ジェネリクスの型テンプレートでは型パラメータを含む Vec 要素を拒否し、単相化後の具体型は再度検証する）。`Type::is_vec_elem_allowed` で typeck と ADT フィールド検証を共有（再帰 `(struct Node [children: (Vec Node)])` 可）。codegen は要素の LLVM サイズを `risp_vec_new` に渡し、型付きスロットへ store/load する。`vget` は Copy 要素専用で `str`/`Rc`/`Weak` を retain し（一時 Vec の drop より前）、ムーブ要素（`Named`/`Box`/`Vec`）は `VecGetMoveElem` で `vpop!`/`vget-ref` を案内する。`vpop!` は `risp_vec_pop_ptr` で末尾を縮小し、所有権を移してスロットを zero してから返す（空 pop は実行時 abort、一時 Vec は残要素を drop）。`vget-ref` はローカル `Vec<Named>` Var 専用で index 検査前に借用トークンを発行して `(Ref Named)` を返す（スロットポインタを借用し load/drop しない）。非 place の Vec レシーバ / `Field` base は Move の所有一時値として扱い、place のルートは後続引数検査中に借用ガードする。Vec の drop では `needs_drop` な全要素（`Named`/`Box`/`Vec` は再帰 drop 関数）を release してから `risp_vec_free_raw` を呼ぶ
- codegen 側の機構: `needs_drop` / `emit_drop` / `emit_retain` / `store_owned` / `load_owned`（Move=take で alloca を zero、Place=観測のみ）。再帰 enum は `emit_drop_fn_bodies` が名前付き drop 関数を生成してコンパイル時再帰を回避。`while`/`loop` 本体の破棄される owned 結果は drop、`break` は脱出スコープのローカルを drop/zero、self-TCO は非引数 owned ローカルを drop 後に zero する
- `(Ref T)`（表示は `&T`、パーサ構文は `(Ref T)` のみ）は関数引数可だが、関数から返せず、ADT フィールド/グローバルにも置けず、ムーブも不可（延命禁止の制限付き保証）。`(borrow x)` はローカル `Named` `Var` のみを受け付け `(Ref Named)` を返す（scalar/`str`/`Vec` などは `BadOperand`）
- 借用検査は関数ごとの `BorrowCtx` が `(borrow x)` / `(vget-ref v i)` / `rc-deref` の `Named` ペイロードごとにトークン（source と所有数）を発行する。`Ref` ローカルは `let` スコープ終端までトークンを所有し、別 `Ref` へのエイリアスはトークンを共有する。一時 `(borrow x)` / `(vget-ref v i)` / `(field (rc-deref r) f)` は関数引数なら呼び出し検査終了時、式結果として使われないならその式・分岐・ループ本体の終端で即解放する。ソースの move / `set!` / shadow は有効トークンがある間拒否し、ソースがスコープ外に出る `Ref` は `RefOutlivesSource` で拒否する。`vget-ref` はローカル `Var` の `Vec<Named>` のみ可（一時式は `VecGetRefTemporary`、非 `Named` 要素は `BadOperand`）。Vec のルートローカル（`Var` または `Field` 連鎖）が借用中の `vpush!` / `vpop!` は `MutateWhileBorrowed` で拒否する
- `(rc-deref e)` は `(Rc T)` のペイロードを読む。Copy スカラー/`bool` はコピー、`str` / `(Rc U)` は inner を retain してから一時 outer Rc を drop、`Named` はローカル `Rc` `Var`（厳密に `Var`）からのみ `(Ref Named)` として借用トークンを発行する（非 `Var` は `RcDerefTemporary`）。`Box` / `Vec` ペイロードは `RcDerefMovePayload` で拒否。null Rc は `risp_rc_null_fail` が `risp runtime error: rc-deref on null Rc` を出して abort。`match` は所有権のある enum 値のみ可で、`Ref`/`rc-deref` 経由の match-by-ref は未対応
- `(set-field! base field value)` は特殊形式（`ExprKind::SetField`、field は bare ident リテラルで resolve/macroexpand の変数置換対象外）。base はローカル `Var` または `Var` に根ざす `Field` 連鎖のみ可（一時式は `SetFieldTemporary`）、ルートが `Ref`/`Rc` または base が struct `Named` でない場合は `SetFieldTarget`（移動済みルートは `UseAfterMove`）。base を `Ref` で検査し、借用中のルートは `MutateWhileBorrowed`。値評価中はルートに借用ガードを張って `set!`/move/shadow/同一ルートへの `set-field!`/`vpush!`/`vpop!` を拒否する（Copy フィールド読み取りは可）。`Ref`/`Rc` 経由のフィールド更新は不可。codegen は `emit_field_ptr` → 値評価 → `store_owned`（旧フィールドを drop して新値を所有権ごと格納）
- 型・名前検証: 予約名（builtin / special form / 型キーワード / `__`・`risp_` 接頭辞）は定義・trait/impl メソッド名で拒否。`unit` は値位置（引数・`let` 束縛・ADT フィールド/ペイロード・ラッパー内側・ジェネリクス型引数・trait impl 対象）で拒否し、戻り値/式結果は可。引数・フィールド・variant の重複を拒否し、struct/enum の前方参照は宣言先行登録の 2 パスで解決（Box/Rc/Weak 経由の Named フィールド/ペイロードは相互再帰含め可、直接 Named は `BadAdtField`）。`main` は `[] -> i32` 必須で実際のシグネチャを診断に含める。パーサは式/型それぞれ深さ 64 制限（`nesting is too deep`）。配列要素型は `Type::is_array_elem_allowed` で検証し、`Box`/`Rc`/`Weak`/`Vec` 内・ADT フィールド/ペイロード・`extern "C"`・`(borrow ...)` 元・`main` 戻り値では拒否する。generic の `(Array T N)` は単相化後の具体型でも配置を再検証する（不正要素型は `BadArrayElem`、extern は `BadExternType`）。`Vec` 要素型は `Type::is_vec_elem_allowed` で検証し、generic テンプレートでは型パラメータを含む要素型を拒否、単相化後の引数・戻り値型は `resolve_type` で再検証する
- enum ペイロード構文: 省略形（バリアント直後のプリミティブ型キーワードまたは `(` で始まる型。例: `Some i32` / `Cons (Box List)`）と明示形 `Variant: Type`（`:` の後ろの型は必須。例: `Just: (Box Point)`）に対応。省略形では bare 識別子が次の unit variant になるため `(enum E A Point)` は A と Point の 2 つの unit variant。省略形ペイロードの直後に別の型キーワードがあると `EnumExtraPayload` パースエラーになり、明示形の使用を案内する。Named 型は直接置けず Box/Rc/Weak で包む必要があり、`A: Point` は型検査で `BadAdtField`、`A: (Box Point)` は前方参照も含めて可（相互再帰 ADT も可）
- 比較・演算・表示: `< <= > >=` は同型の数値のみ（`bool`/`str` は `BadOperand`）。`=`/`!=` は同型の数値/`bool`/`str`（str は `risp_str_eq` の内容比較）、struct/enum/unit の等価比較は未対応（`BadOperand`）。整数リテラルはコンパイル時範囲検査（i32 は `IntLitOverflow`、i64 は構文解析エラー）、実行時の整数 `+`/`-`/`*` は幅に応じた二の補数 wrap、`/`・`mod` はゼロ除算と `INT_MIN / -1` を abort。float は IEEE（0 除算で inf/nan）、`mod` は `frem`/`fmod`。float→int キャストは飽和（NaN→0、範囲外 clamp、切り捨て）。`\0` エスケープは字句エラー（実行時 NUL 終端）。`str` の順序比較は拒否。`rc-deref` は null Rc で `rc-deref on null Rc` を stderr に出して abort
- `to-str` / 浮動小数表示: `to-str` は `i32`/`i64`/`f32`/`f64`/`bool`/`str` を所有 `str` に変換（それ以外は `BadOperand`）。`to-str`/`print`/`println` の浮動小数はランタイムの最短往復 `%g` フォーマッタ（f64 は精度 1..17、f32 は 1..9 を試し `strtod`/`strtof` で往復一致を確認）を共有する。`123456.789`・`3.14` は保存され、NaN は `nan`、±inf は `inf`/`-inf`、負のゼロは `-0`、指数表記は `%g` 形式（例 `1e+20`）
- ジェネリクス単相化: 型引数は呼び出し時に推論され、呼び出しサイトで trait bound の `impls` 有無を検査する（なければ `MissingImpl`）。未使用のジェネリック関数本体は単相化まで型検査されず、具体的型引数で置換後に本体を再検査・具体型を再 `resolve_type` する。型引数のネスト深さ 16・インスタンス数 128 が上限（`GenericInstantiationLimit`）。キャッシュキー `(name, type_args)` と `mangle_mono`/`mangle_method`（長さ付き単射エンコード）は決定的。generic struct/enum は未対応

### 新機能の配線順

lexer（新トークンがあれば）→ parser → ast → resolve（import で AST をマージするなら span を `SourceMap` に shift）→ typeck（ムーブ型なら `is_move_type` も）→ codegen（ヒープ所有なら drop/retain も）→ 必要なら runtime/risp_rt.c → REPL の runtime マッピング/worker 反映 → e2e フィクスチャ追加。組み込み呼び出しの追加・変更は `src/builtins.rs` の表（`Arity` / `Operands` / `Lowering`）を更新し、typeck / codegen の対応分岐と runtime / REPL マッピングを揃える。特殊形式は `SPECIAL_FORMS` と parser/AST に追加する。既存の手書きスタイルに合わせる。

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

インライン unit test は現在 **184** 個: `builtins.rs` 4、`codegen.rs` 3、`diagnostic.rs` 6、`lexer.rs` 15、`macroexpand.rs` 15、`parser.rs` 18、`repl.rs` 14、`resolve.rs` 32、`sourcemap.rs` 6、`typeck.rs` 71（`ast.rs`/`main.rs` は 0）。統合テストは `tests/examples.rs` 6（e2e 2 + ヘッダ検証 4）、`tests/repl.rs` 23、`tests/modules.rs` 18、`tests/runtime_checks.rs` 14、`tests/determinism.rs` 2（合計 63 ・総計 247）。`cargo test` で全 247 テストが通ることを確認済み。

統合テストの範囲: `tests/examples.rs`（e2e）、`tests/repl.rs`（piped REPL、コメント/デリミタ、EOF、worker クラッシュ隔離と flush、last-wins 再定義/ロールバック、trailing comment、`(defnx)` 境界、import/reexport、`to-str`/`rc-deref`/`vpop!` JIT マッピング、SourceMap 診断）、`tests/modules.rs`（import 先 parse/type/macro 診断の実ファイル位置、import 循環・自己 import・reexport 自己循環の file/line/col/caret、ネスト import、検索パス/優先順位、run オプション伝播、reexport ファサード/診断、逐次 let 書き換え、mangle 衝突回避）、`tests/runtime_checks.rs`（配列/ベクタ境界、除算/オーバーフロー、null `rc-deref`、正常系、`risp run` の一時出力削除/終了コード伝播/シグナル報告/コンパイル失敗時の成果物なし）、`tests/determinism.rs`（`risp emit-llvm` のバイト一致）。codegen の HashMap 走査順が IR に出る箇所はソートなどの決定的順序を保つ。

## Git / PR 規約

- コミットは **ユーザーが明示的に依頼したときだけ**
- コミットメッセージ: `<type>: <概要> - <詳細>`（type は feat/fix/refactor/chore/docs/build、概要は日本語60文字以内）
- ブランチは `feat/<name>` 等で切り、Issue 単位の小さい PR にする
- PR 本文の見出し（日本語）: `### 概要` / `### 変更内容` / `### 動作確認` / `### 備考`
