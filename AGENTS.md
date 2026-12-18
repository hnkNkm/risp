# Repository Guidelines

## Project Overview

Risp is a statically typed, Lisp-like language (`.rsp`) with Rust-style types, compiled to native executables through LLVM. The compiler is a single Rust binary crate (`risp`, edition 2024, MIT) using `inkwell` 0.9 with LLVM 18.1. Run `cargo risp run examples/hello.rsp` to build and execute a program.

Current syntax and semantics:

- Types: `i32`, `i64`, `f32`, `f64`, `bool`, `str`, `unit`, `(Array T N)`, `(Vec T)`, `(Box T)`, `(Rc T)`, `(Weak T)`, `(Ref T)`, plus named `struct`/`enum` types. Parser syntax for references is `(Ref T)`; `&T` is display-only. Type annotations are required on `defn` parameters/returns and `def`/`let` bindings. `(Array T N)` is a Copy LLVM aggregate `[N x T]` passed/returned by value; elements are `i32`/`i64`/`f32`/`f64`/`bool`, and arrays are allowed in regular, generic (after substitution), trait, and impl method signatures but rejected in `extern "C"`, ADT fields/payloads, `Box`/`Rc`/`Weak`/`Vec` elements, `(borrow ...)` sources, and `main` return.
- Forms: `defn`, `def`, `let`, `if`, `do`, `while`, `loop`, `break`, `(set! x v)` (local/parameter only, type `unit`), `(set-field! base field value)` (special form; local struct place update, field name literal, type `unit`), `(as T e)` (numeric casts), `(array T ...)`, `aget`, `aset!`, `alen`, `(box e)`, `unbox`, `(vec T)`, `vpush!`, `vpop!`, `vget`, `vget-ref`, `vlen`, `rc`, `rc-clone`, `rc-deref`, `downgrade`, `upgrade`, `rc-is-null`, `borrow`, `to-str`, `str-concat`, `str-len`, `print`, `println`.
- Arithmetic/comparison/logic: `+`, `-`, `*` are n-ary; unary `(- x)` is negation. `/` and `mod` are binary. `<`, `<=`, `>`, `>=` compare same-type numerics/bools; `=` and `!=` also compare `str` by content through `risp_str_eq` (ordering comparisons on `str` are rejected). `and`/`or` short-circuit. `not` is unary. String escapes accept `\n`, `\t`, `\r`, `\\`, `\"`; `\0` is rejected because runtime strings are NUL-terminated.
- Data types: `(struct Name [field: T ...])`, `(enum Name Variant ...)`, `(field e f)`, and exhaustive `(match e (Variant binder) ...)`. Enum payloads accept legacy shorthand (`Some i32`, `Cons (Box List)` — starts with a primitive type keyword or `(`; bare identifiers are always the next unit variant, so `(enum E A Point)` is two unit variants `A` and `Point`) and explicit `Variant: Type` syntax (`Just: (Box Point)`; the type after `:` is required). Bare Named payloads are not allowed directly (`A: Point` reaches typeck and fails as `BadAdtField`); wrap them in `Box`/`Rc`/`Weak` (`A: (Box Point)`), including forward references. Match arms are `(UnitVariant body)` or `(PayloadVariant binder body)`; missing/duplicate arms and binding mismatches are errors.
- Ownership/reference runtime: `(Rc T)` via `(rc e)`, `rc-clone`, `rc-deref`, `downgrade`, `upgrade`, `rc-is-null`; `(borrow x)` produces `(Ref T)` for a local `Named` variable. `(rc-deref e)` copies scalar/`bool` payloads, retains `str`/`(Rc U)` payloads before dropping a temporary outer Rc, borrows a local Rc's `Named` payload as `(Ref Named)` with a borrow token (non-`Var` Named → `RcDerefTemporary`, `Box`/`Vec` payload → `RcDerefMovePayload`, null Rc → runtime abort). `(set-field! base field value)` updates a field on a local struct place (temporary → `SetFieldTemporary`, `Ref`/`Rc`/non-struct → `SetFieldTarget`), drops the old owned field value and stores the new one, and guards the root local against side effects while evaluating the value. Shared references are allowed as function parameters, but `(Ref T)` cannot be returned, stored in ADT fields, or placed in globals, and cannot be moved out of. Borrow lifetimes are token-based and expression-scoped: a temporary `(borrow x)` (call argument or discarded expression) is active only while that call/expression is checked and is released immediately afterward; a `Ref` local owns its borrow token until its `let` scope ends, and `let` aliases of a `Ref` share the same token. Moving, assigning, or shadowing a source is rejected while any token is active, and a `Ref` outliving its source is `RefOutlivesSource`. `(vget-ref v i)` borrows an element of a local `Vec<Named>` variable in place, returns `(Ref Named)` with a fresh token on `v` (non-`Var` args and non-`Named` elements are rejected), and follows the same lifetime rules; `vpush!`/`vpop!` are rejected with `MutateWhileBorrowed` while the Vec root local (a `Var` or `Field` chain rooted at one) is borrowed. `(vpop! v)` transfers the last element out by ownership (empty pop aborts at runtime); `(vget v i)` only copies copy elements and rejects move elements (`Named`/`Box`/`Vec`) with `VecGetMoveElem`, pointing to `vpop!`/`vget-ref`.
- Traits/impls: `(trait Name (method [self ...] -> T)*)` and `(impl Trait for Ty (method [self ...] -> T body)*)`. Dispatch is static. Method names are global across traits and must be unique; the first parameter must be bare `self`.
- Generics: `(defn f [T] [x: T] -> T ...)` and trait-bounded `(defn f [T: Trait] ...)`. Type parameters come before value parameters; calls are monomorphized in typeck and cached deterministically. Monomorphization limits are a type-argument nesting depth of 16 and at most 128 instances (`GenericInstantiationLimit`). Generic `struct`/`enum` definitions are not supported.
- Macros: `(defmacro name [params] template)`, expanded before typeck. Expansion is only partially hygienic: template-introduced `let`/`match` binders are gensymmed, while free identifiers in templates resolve at the call site. Arguments are expanded first; `set!` macro targets must resolve to a variable; duplicate params, builtin/special-form/top-level name collisions, arity mismatches, and expansion depth beyond 64 are errors.
- Modules: optional first `(module name)`; `(import name)` searches `name.rsp` in the importer's directory, then the entry file's directory, then `-I/--include` dirs in order, then `RISP_PATH` dirs in order (first hit wins; no cross-dir merging), prefixes imported globals with `name/`, and rejects cycles/name mismatches/name collisions across canonical paths. Import and re-export are supported in normal builds and the REPL (base directory: current working directory; `(module …)` is stripped in the REPL). Module and import names must be a single segment matching `[A-Za-z_][A-Za-z0-9_-]*` (validated before any path join); resolve errors inside imported modules carry the imported file/source for diagnostics.
- Re-exports: top-level `(reexport mod)` (all module exports), `(reexport mod/item)`, and `(reexport mod/item as alias)` add resolve-time aliases from `current/alias` (bare in the entry file and REPL) to the canonical `origmod/item`; canonical definitions are not duplicated. Exports are a module's own top-level globals (Function, GenericFunction, Const, Extern, Struct, Enum type + variants, Trait, DefMacro) plus its re-exported aliases; impl blocks are not exports. References (calls, vars, type names, trait bounds, impl trait/for types, match variants, macro templates) are rewritten scope-aware across the merged program so locals/params/macro params/type params shadow aliases; alias names are also included in the re-exporting module's prefixing globals so unqualified use works inside that module. Chains are transitive, a re-export may implicitly load the target module through the same search path, and the current module/cycles are rejected. Aliases must not collide with the current module's own globals or other re-exports, nor with builtins/special forms/type keywords/`__`/`risp_`; `(reexport mod as alias)` is rejected (flat namespace), unknown items and malformed targets/aliases (validated before filesystem lookup) are resolve errors with spans. `(reexport mod)` expansion iterates exports in sorted order for deterministic errors.
- FFI: `(extern "C" name [params] -> ret)` for C ABI calls; `str` maps to C strings at the boundary. Arrays and ADTs are rejected with `BadExternType`.
- Validation: definition/method/variant names cannot collide with builtins, special forms, type keywords, `__`/`risp_` internal prefixes, or other definitions. `unit` is rejected in value positions (parameters, `let` bindings, ADT fields/payloads, wrapper inners, generic type arguments, trait impl target) but allowed as a return/expression result. Duplicate parameters/fields/variants are rejected; struct/enum declarations are registered in a first pass so forward references through allowed wrappers resolve. Array element types are validated against `Type::is_array_elem_allowed`; array placement is rejected inside `Box`/`Rc`/`Weak`/`Vec`, ADT fields/payloads, `extern "C"`, `(borrow ...)` sources, and `main` return; generic `(Array T N)` signatures are validated again after monomorphization. `Vec` element types are validated against `Type::is_vec_elem_allowed` (scalars/`bool`/`str`/`Named`/`Box`/`Rc`/`Weak` with payload-safe inner/`Vec` recursively; `unit`/`Array`/`Ref`/invalid wrapper payloads rejected); generic templates reject Vec elements containing any type parameter (even inside wrappers), and monomorphization re-runs `resolve_type` on concrete substituted parameter/return types. `main` must have signature `[] -> i32`, with a diagnostic showing the actual signature (generic/extern `main` rejected).
- Memory model: `Named`, `(Box T)`, and `(Vec T)` are move types (moved locals are zeroed; use after move is a `TypeError`). Numerics, `bool`, `Array`, `str`, `(Rc T)`, `(Weak T)`, and `unit` are Copy-like; using `str`/`Rc`/`Weak` retains/runs reference-count operations. Arrays are copied by value on `let`, `set!`, call arguments, and returns (callee `aset!` does not affect the caller's array). Ownership tracking uses `is_move_type` plus per-local `moved` flags, with drop/retain handled in codegen. There are no lifetimes and no GC.
- Runtime checks: `aget`/`aset!` bounds-check and abort on out-of-range indices; integer `/`/`mod` abort on zero divisor and `INT_MIN / -1` overflow; float→int casts saturate (NaN→0, out-of-range clamps, otherwise truncates); `rc-deref` aborts with `risp runtime error: rc-deref on null Rc` on a null Rc. `str` equality is content-based via `risp_str_eq`; ordering is rejected. `to-str` converts `i32`/`i64`/`f32`/`f64`/`bool`/`str` to an owned `str`; floats use a shortest round-trip `%g` formatter shared by `to-str`/`print`/`println` (NaN `nan`, ±inf `inf`/`-inf`, negative zero `-0`).
- Current limits: `Vec` elements support `i32`/`i64`/`f32`/`f64`/`bool`/`str`, `Named`, `Box`/`Rc`/`Weak` whose inner type is payload-safe (scalars, `bool`, `str`, `Named`, `Box`, `Rc`, `Vec`; `unit`/`Array`/`Ref`/nested `Weak` are rejected), and nested `Vec` with allowed elements; move elements (`Named`/`Box`/`Vec`) use `vpop!` (ownership transfer; empty pop aborts at runtime) or `vget-ref` (local `Vec<Named>` only, returns `&Named` with a borrow token); `vget` only copies copy elements and rejects move elements; `vpush!`/`vpop!` reject mutation while the Vec root local is borrowed; generic templates reject Vec elements containing a type parameter; arrays are Copy `[N x T]` aggregates allowed in regular/generic/trait/impl signatures (elements `i32`/`i64`/`f32`/`f64`/`bool`) but rejected in `extern "C"`, ADT fields/payloads, `Box`/`Rc`/`Weak`/`Vec` elements, `(borrow ...)` sources, and `main` return; no closures; no generic structs/enums; no trait objects/dynamic dispatch; `str` has equality but no ordering.

## Architecture & Data Flow

Normal compilation path (`src/main.rs`):

```
.rsp
  → lexer::lex
  → parser::parse (S-expressions → AST)
  → resolve::resolve_with_options (module/import search paths, qualified-name prefixing, re-export alias resolution)
  → macroexpand::expand (collect/remove defmacro, hygienic expansion)
  → typeck::TypeCk::check (types, ownership/borrows, trait/impl validation, generic monomorphization)
  → codegen::Codegen::compile_program (LLVM IR, drop/retain, self-TCO, recursive drop functions)
  → module.verify()
  → object file
  → cc link with runtime/risp_rt.c → native executable
```

- `src/builtins.rs` is the single source of truth for call-form builtins: `BUILTINS` stores `name`, `arity`, `operands`, and `lowering`, consumed by typeck (operand checking), codegen (IR lowering), and macroexpand (collision checks). `SPECIAL_FORMS` lists parser/AST-recognized form heads; special forms are not builtin table entries.
- Diagnostics flow: frontend errors use `LexError`/`ParseError` wrapped in `FrontendError`; each later stage has its own thiserror enum (`ResolveError`, `MacroError`, `TypeError` shared by type checking and ownership checks; `CodegenError::{Llvm, Internal}`). `src/diagnostic.rs` renders rustc-style `error:` headers, file:line:col, and caret spans, taking byte offsets as input while reporting columns and caret offsets/widths as Unicode scalar-value counts within the line; multiline spans clamp the caret to the end of the first line, and `UnexpectedEof` uses `Loc::eof` at the end of the last source line.
- The REPL is a separate execution path in `src/repl.rs`: it accumulates definition source in a `Session`, re-parses/rechecks the accumulated program, and evaluates expressions by first validating a non-printing wrapper `(defn <fresh-repl-main> [] -> i32 (do <input> 0))` (so unit/non-printable expressions are accepted and real errors surface), then trying `(do (println <input>) 0)`; printable results JIT with printing, while non-printable/unit expressions fall back to JITting the validated non-printing wrapper for side effects only. The synthetic name is made fresh against user definitions. Input tracking ignores string literals and `;` line comments, skips whitespace/comment-only input, and reports `UnexpectedEof` on EOF with an unfinished buffer. It JITs through inkwell's `ExecutionEngine` (`OptimizationLevel::None`), calls `Target::initialize_native`, and maps libc/runtime symbols into the engine with `add_global_mapping`. Runtime symbols are retained via the static runtime library built by `build.rs`. Commands: `:help`/`:h`, `:clear`, `:defs`, `:quit`/`:q`/`:exit`. Imports in the REPL go through `resolve::prepare_repl` with the same CLI `-I` / `RISP_PATH` options and resolve relative to the current working directory.
- `build.rs` compiles `runtime/risp_rt.c` into a static library with `cc` for JIT host linkage. Native `build`/`run` links the generated object directly with `runtime/risp_rt.c` using `$CC` (default `cc`).

## Key Directories

| Path | Role |
|---|---|
| `src/` | Compiler crate modules (see table below) |
| `runtime/` | C runtime (`risp_rt.c`, `risp_rt.h`): strings, boxes, generic Vec, Rc/Weak |
| `examples/` | Happy-path `.rsp` programs and e2e fixtures; `examples/math.rsp` is a helper module without expectations |
| `examples/errors/` | Diagnostic e2e fixtures with `;;! error_at`/`error_contains` headers |
| `tests/` | Integration harnesses: `examples.rs` (e2e discovery/diagnostics), `repl.rs` (piped REPL), `modules.rs` (module diagnostics/search paths), `runtime_checks.rs` (runtime abort/safety), `determinism.rs` (`emit-llvm` determinism) |
| `build.rs` | Compiles static runtime for JIT host linking and emits rerun-if-changed directives |
| `flake.nix`, `flake.lock`, `.envrc` | Nix dev shell with LLVM 18.1, Rust stable + extensions, cargo tools, lldb |
| `.cargo/config.toml` | Defines `cargo risp` alias → `cargo run --quiet --` |
| `README.md` | Japanese language spec/user docs and roadmap |
| `CLAUDE.md` | Japanese contributor/Claude guidance synced with current behavior |
| `AGENTS.md` | This guidance file |

There are no CI workflows, docs directory, or scripts directory.

## Development Commands

Run inside the Nix dev shell when needed (`nix develop` or `direnv allow` after `.envrc` does `use flake`). LLVM 18.1 is required; the flake sets `LLVM_SYS_181_PREFIX`.

```sh
nix develop
cargo build
cargo test                         # unit + integration tests
cargo test --test examples         # e2e examples only
cargo test --test repl             # piped REPL integration tests
cargo test --test modules          # module diagnostics and search-path tests
cargo test --test runtime_checks   # runtime abort/safety checks
cargo test --test determinism      # emit-llvm determinism
cargo test examples_match_expectations
cargo test error_examples_match_diagnostics
cargo test --bin risp              # inline unit tests only
cargo clippy --all-targets
cargo fmt --check                  # formatting gate (must pass)
```

Compiler CLI (direct binary or alias):

```sh
cargo risp [-I <dir>]... build <input.rsp> [-o <out>]
cargo risp [-I <dir>]... run <input.rsp>
cargo risp [-I <dir>]... emit-llvm <input.rsp>   # LLVM IR to stdout
cargo risp emit-ast <input.rsp>    # debug AST dump (does not resolve imports)
cargo risp [-I <dir>]... repl
```

- Default output path for `build`/`run` is `<input-stem>` in the current working directory; `-o`/`--output` overrides it.
- `-I`/`--include <DIR>` is a repeatable global option (accepted before or after the subcommand). Module search order is importer directory → entry file directory → `-I` dirs in order → `RISP_PATH` dirs in order (empty `RISP_PATH` entries ignored; first hit wins).
- Native linking emits a temporary `<output>.o` next to the output path, links it with `runtime/risp_rt.c`, then removes the object on success.
- `$CC` selects the native linker/driver; default is `cc`.
- REPL definitions (`defn`, `def`, `defmacro`, `struct`, `enum`, `extern`, `trait`, `impl`, `import`, and `reexport`) persist across inputs; `import` and `reexport` resolve through the same current-dir/`-I`/`RISP_PATH` search, and `(module …)` is stripped. Re-export in the REPL creates bare aliases usable by subsequent expressions/definitions. Expressions are typechecked with a non-printing wrapper first; printable results are printed, while unit/non-printable expressions execute side effects without printing. Whitespace/comment-only input is skipped, and EOF with an unfinished expression reports an error.

## Code Conventions & Common Patterns

- Add features in pipeline order: lexer (new token only if needed) → parser → AST → resolve (if names/modules are affected) → macroexpand (if macros can generate it) → typeck (update `is_move_type` for new move types and all validation) → codegen (drop/retain/TCO and extern declarations) → runtime if heap-backed → REPL symbol mapping if runtime functions change → e2e fixtures. Match the existing hand-written recursive-descent/byte-offset style and `thiserror` error enums.
- Builtin changes: add/update the `Builtin` entry in `src/builtins.rs` (`Arity`, `Operands`, `Lowering`), handle the `Operands` variant in `typeck::check_builtin_call`, handle the `Lowering` variant in `codegen`, and add runtime/repl mapping when a new C symbol is involved. Special forms belong in `SPECIAL_FORMS` and parser/AST handling, not in `BUILTINS`. Keep `BUILTINS` and `SPECIAL_FORMS` disjoint (there is an inline test).
- Macros: `macroexpand::expand` removes macro definitions before typeck. Macro arguments are expanded before substitution. Template-introduced `let` binders are gensymmed `__risp_macro{counter}_{name}` using sequential scopes; `match` binders get a fresh name per arm. `set!` on a template binder maps to its fresh name; `set!` on a macro argument requires an `ExprKind::Var` (otherwise `MacroError::SetTarget`). Macro names cannot duplicate another macro, shadow builtins (`BuiltinShadow`), or collide with special forms/top-level names (`InvalidName`); duplicate params are `DuplicateParam`; expansion depth is capped (`ExpansionLimit`). Only template-introduced binders are renamed; free identifiers in templates still resolve at the call site.
- Lexer: identifiers are ASCII (`is_ident_start`/`is_ident_continue`, with `/` allowed for qualifiers), strings are decoded char-wise and advance by `len_utf8`, so UTF-8 string literals and escapes are handled without slicing mid-character; stray non-ASCII characters report the actual char and byte offset. String escapes are `\n`, `\t`, `\r`, `\\`, `\"`; `\0` is rejected (`LexError::InvalidEscape`) because runtime strings are NUL-terminated. Number suffixes must match literal kind: integer literals accept `i32`/`i64`, float literals accept `f32`/`f64`, otherwise `LexError::SuffixMismatch`.
- `str` equality/inequality only: compare `str` with `=`/`!=` (lowered to `risp_str_eq`); ordering comparisons on `str` are rejected with `BadOperand`.
- Traits/impls: validate bare `self` first parameters for both trait and impl methods (`InvalidTraitMethodReceiver`/`InvalidImplMethodReceiver`), reject unknown impl methods (`MethodNotInTrait`), missing trait methods (`MissingImplMethod`), duplicate impls, and method names colliding with builtins/special forms (`TraitMethodNameCollision`). Trait methods are globally unambiguous; calls resolve to mangled impl functions (`mangle_method`).
- Ownership/memory invariants: keep typeck's move rules and codegen's `is_move_type`/`needs_drop`/`emit_drop`/`emit_retain`/`store_owned`/`load_owned` synchronized. Move types are taken on consuming use (alloca zeroed); Copy references to `str`/`Rc`/`Weak` retain (Weak uses `risp_weak_from`), and drops release/dec strong/weak counts as applicable. Recursive named types use generated drop functions to avoid compile-time recursion. Keep codegen extern declarations, `runtime/risp_rt.{c,h}`, and `repl.rs` extern declarations/`map_runtime_symbols` in sync.
- Array ABI invariants: `Type::Array` lowers to LLVM first-class aggregate `[N x T]` (never a stack pointer). Locals/params use entry allocas; `let`/`set!`/arguments/returns load and store aggregates by value (Copy). `aget`/`aset!` address a local `Var` alloca directly and materialize rvalue arrays into entry temporaries; `aset!` evaluates array, index, value, then bounds-checks. `if`/`match` array results use aggregate phis, and self-TCO stores new aggregate arguments into parameter allocas. Array literals build aggregate values with `get_undef` + `build_insert_value`.
- Generic instantiation: monomorphize in typeck with deterministic cache keys `(name, type_args)` and `mangle_mono`; append generated `Function`s to the program before codegen. Preserve deterministic naming. Limits: type-argument nesting depth 16 and max 128 instances (`GenericInstantiationLimit`).
- Deterministic codegen: never emit IR in HashMap iteration order. Sort keys where emission order is observable (e.g., drop function bodies in `emit_drop_fn_bodies`) and use ordered `Vec`s for source-ordered items; `tests/determinism.rs` checks repeated `emit-llvm` runs are byte-identical.
- Diagnostics/errors: include source `Span`s in new error variants and implement `span()` so `main.rs`/`repl.rs` can render carets. Columns and carets are char-counted; clamp multiline caret width to the first line and render EOF errors at the end of the last source line via `Loc::eof`. Keep diagnostic text stable where tests use `error_contains` substrings.
- Style/git: follow existing Rust 2024 code and Japanese README/CLAUDE prose. Commit only when explicitly requested; commit format `<type>: <概要> - <詳細>` with Japanese summary ≤60 chars (types: `feat`/`fix`/`refactor`/`chore`/`docs`/`build`). Work on small `feat/<name>` branches; PR headings in Japanese: `### 概要`, `### 変更内容`, `### 動作確認`, `### 備考`.

## Important Files

| File | Responsibility |
|---|---|
| `src/main.rs` | CLI (`build`/`run`/`emit-llvm`/`emit-ast`/`repl`), pipeline orchestration, diagnostic rendering, object emission and native `cc` linking |
| `src/builtins.rs` | Builtin metadata table (`Arity`, `Operands`, `Lowering`) and `SPECIAL_FORMS`; shared by typeck/codegen/macroexpand |
| `src/lexer.rs` | Hand-written tokenizer with byte spans, UTF-8 strings, numeric suffixes |
| `src/parser.rs` | Hand-written recursive-descent S-expression parser; top-level forms and expression special forms |
| `src/ast.rs` | `Type`, `ExprKind`, `TopLevel`, spans; `Expr.ty` filled by typeck |
| `src/resolve.rs` | Single-file modules, search paths (`resolve_with_options`, `-I`/`RISP_PATH` include-dir helper), module-name validation, canonical-path cycle/identity checks, module exports/re-export aliasing and scope-aware reference rewriting, imported-file error origin, REPL import/re-export preparation |
| `src/macroexpand.rs` | `defmacro` collection/removal, argument-first expansion, hygienic binder renaming, `MacroError` |
| `src/typeck.rs` | Type checking, ownership/move tracking, trait/impl validation, generic monomorphization, `TypeError` |
| `src/codegen.rs` | Largest module: LLVM IR generation, runtime declarations, drop/retain, recursive drop functions, self-TCO, array aggregate ABI (`[N x T]`), `CodegenError` |
| `src/repl.rs` | Session accumulation, comment-aware multiline balance, dual non-printing/printing wrapper JIT evaluation, command handling, runtime symbol mapping |
| `src/diagnostic.rs` | UTF-8 char-based location calculation and rustc-style caret rendering (multiline clamp, EOF location) |
| `runtime/risp_rt.c`, `runtime/risp_rt.h` | C runtime for `str`, `Box`, generic `Vec` (type-erased elements), generic `Rc`/`Weak`, reference counting, allocation, bounds/arithmetic failure, saturating casts |
| `build.rs` | `cc` build of static `risp_rt` library and rerun triggers for runtime changes |
| `tests/examples.rs` | Discovers and runs happy/error examples from `;;!` headers with strict stdout/header validation and isolated temp dirs |
| `tests/repl.rs` | Spawns `risp repl` with piped stdin and checks session, comment, unit/non-printable, EOF, `-I`/`RISP_PATH` import, and re-export behavior |
| `tests/modules.rs` | Builds module programs to check imported diagnostics, `-I`/`RISP_PATH`/search-order behavior, and re-export facades/diagnostics |
| `tests/runtime_checks.rs` | Builds and runs programs that abort on array bounds, division/overflow, and cast checks |
| `tests/determinism.rs` | Repeat `risp emit-llvm` runs for byte-identical IR on strings/generics/drop glue |
| `examples/*.rsp`, `examples/errors/*.rsp` | Feature and diagnostic fixtures |
| `Cargo.toml`, `Cargo.lock` | Crate metadata, pinned dependency graph, aliases live in `.cargo/config.toml` |
| `flake.nix`, `flake.lock`, `.envrc` | Reproducible Nix toolchain/LLVM environment |
| `README.md`, `CLAUDE.md` | Japanese user docs and contributor/AI notes; verify current behavior against source when wording disagrees |

## Runtime/Tooling Preferences

- Rust-only implementation: no JavaScript or Python tooling/scripts are part of the project.
- Nix flake provides Rust stable (with `rust-src`, `rust-analyzer`, `clippy`, `rustfmt`, `llvm-tools-preview`), LLVM 18.1 packages, `pkg-config`, `openssl`, `libffi`, `libxml2`, cargo extensions (`cargo-watch`, `cargo-edit`, `cargo-nextest`, `cargo-audit`, `cargo-expand`), `lldb`, and macOS `libiconv`. `.envrc` uses `use flake`; the shell sets `LLVM_SYS_181_PREFIX`.
- Dependencies are intentionally small: `clap` 4 (derive), `inkwell` 0.9 (`llvm18-1`), `thiserror` 2; build dependency `cc` 1. `Cargo.lock` is committed. LLVM is hard-pinned to 18.1 through inkwell/llvm-sys; do not assume another LLVM version works.
- Runtime behavior: `str` is refcounted (`risp_str_*`), `Box` allocates/frees through `risp_box_*` (allocation aborts on OOM), `Vec` uses the type-erased `risp_vec_*` API (`risp_vec_new(size_t)` / `risp_vec_push_slot` / `risp_vec_get_ptr` / `risp_vec_pop_ptr` / `risp_vec_len` / `risp_vec_free_raw`; codegen stores/loads typed slots, retains `str`/`Rc`/`Weak` copy elements on `vget` before dropping a temporary Vec, `vpop!` transfers ownership by loading and zeroing the popped slot (empty pop aborts via `risp_vec_fail`), and drops all elements needing drop (including `Named`/`Box`/`Vec` via recursive drop glue) in a loop before freeing the raw buffer), and `Rc`/`Weak` share a header with strong/weak counts (`risp_rc_*`, `risp_weak_*`). `Rc` payload drop occurs on strong reaching zero, then `risp_rc_after_payload_drop` releases the weak count. Array bounds failures and integer division-by-zero/overflow abort through `risp_array_bounds_fail`/`risp_arith_fail`; float→int casts saturate via `risp_{f32,f64}_to_{i32,i64}`.
- `.gitignore` ignores `/target`, `.direnv/`, `.claude/`, Nix `result*`, `.o` files, and a set of legacy example binaries. Do not commit generated executables/objects. No CI is configured.

## Testing & QA

- Standard Rust test harness with inline `#[cfg(test)] mod tests` modules. Current inline unit tests: 148 across `lexer.rs` (15), `parser.rs` (13), `resolve.rs` (26), `macroexpand.rs` (14), `repl.rs` (8), `diagnostic.rs` (5), `builtins.rs` (4), `typeck.rs` (60), `codegen.rs` (3). Integration test counts: `tests/examples.rs` 6 (2 e2e + 4 header parsing), `tests/repl.rs` 10, `tests/modules.rs` 10, `tests/runtime_checks.rs` 9, `tests/determinism.rs` 2. Diagnostic tests cover UTF-8 char columns/carets, multiline span clamping, and EOF positions; REPL tests cover comment-aware balance, trivia skipping, leading-comment definition detection, unit/non-printable expressions, and `-I`/`RISP_PATH` imports plus re-export forms; resolve/module tests cover path precedence, `RISP_PATH` parsing, `NotFound` searched order, and REPL import/re-export preparation.
- E2E happy path (`tests/examples.rs::examples_match_expectations`): discovers direct `examples/*.rsp` files (not subdirectories), builds with `risp build <file> -o <tmp>/<stem>`, runs it, and checks headers. `;;! stdout: <line>` is repeatable and must match actual stdout exactly (same order and line count) when declared; `;;! exit: <code>` checks the process exit code; malformed `exit:` headers are failures. Files with neither header are skipped silently (used for helper modules such as `examples/math.rsp`).
- E2E error path (`tests/examples.rs::error_examples_match_diagnostics`): discovers direct `examples/errors/*.rsp` files, requires `risp build` to fail, checks stderr contains `:<line>:<col>` for `;;! error_at: <line>:<col>`, and checks every `;;! error_contains: <substring>`; malformed `error_at:` headers (including 0 line/column) are failures. Files with no error expectations are skipped.
- Both e2e suites create per-process/per-test unique temp directories (PID + tag + time + atomic suffix) and remove them on drop via a `TempDir` guard, so tests can run concurrently without collisions.
- `tests/repl.rs` spawns the built binary with piped stdin, verifies `; ok`, printable expression output, unit/non-printable expressions (e.g. `(println "hi")`, `(vec i32)`), comments containing parens, comment-only skipping, runtime operations (`str-concat`, `str-len`, string equality, `Box`, `Vec`, `vpop!` JIT mapping, `Rc`/`Weak`), `-I`/`RISP_PATH` imports, re-export aliases (including implicit module load), and EOF-with-unfinished-buffer errors.
- `tests/modules.rs` builds temporary module programs to check imported diagnostics plus `-I`, `RISP_PATH`, CLI-over-env precedence, entry-dir/include-dir precedence, `run` option threading, and re-export facades/error diagnostics.
- `tests/runtime_checks.rs` builds and runs small native programs to verify array bounds aborts, vector (`vget`) bounds aborts, empty vector `vpop!` aborts, division-by-zero and `INT_MIN / -1` overflow aborts, and that in-bounds/valid arithmetic and vector operations still work.
- `tests/determinism.rs` runs `risp emit-llvm` repeatedly on examples exercising generics/strings/drop glue (including multiple droppable named types) and asserts byte-identical stdout.
- To add e2e coverage, create a new `.rsp` directly under `examples/` (happy path, include `;;! stdout:` and/or `;;! exit:`) or `examples/errors/` (failure, include `;;! error_at:` and/or `;;! error_contains:`). Keep one feature per file, follow existing header/comment style, and avoid nested directories or files without headers when you expect the harness to run them. Error fixtures currently cover lexer/parser issues (including EOF and UTF-8 columns), type errors, ownership, FFI, modules, generics, traits, and macro errors.
- There is no coverage threshold and no CI. Use `cargo test` for the full local check, or the targeted commands above while iterating. `cargo fmt --check` is expected to pass cleanly; keep formatting changes scoped to the files you touch.
