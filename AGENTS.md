# Repository Guidelines

## Project Overview

Risp is a statically typed, Lisp-like language (`.rsp`) with Rust-style types, compiled to native executables through LLVM. The compiler is a single Rust binary crate (`risp`, edition 2024, MIT) using `inkwell` 0.9 with LLVM 18.1. The current implementation is the origin implementation in this repository; run `cargo risp run examples/hello.rsp` to build and execute a program.

Current syntax and semantics:

- Types: `i32`, `i64`, `f32`, `f64`, `bool`, `str`, `unit`, `(Array T N)`, `(Vec T)`, `(Box T)`, `(Rc T)`, `(Weak T)`, `(Ref T)`, plus named `struct`/`enum` types. `(Ref T)` displays as `&T`; the parser accepts the `(Ref T)` form. Type annotations are required on `defn` parameters/returns and `def`/`let` bindings.
- Forms: `defn`, `def`, `let`, `if`, `do`, `while`, `loop`, `break`, `(set! x v)` (local/parameter only, type `unit`), `(as T e)` (numeric casts), `(array T ...)`, `aget`, `aset!`, `alen`, `(box e)`, `unbox`, `(vec i32)`, `vpush!`, `vget`, `vlen`, `str-concat`, `str-len`, `print`, `println`.
- Arithmetic/comparison/logic: `+`, `-`, `*` are n-ary; unary `(- x)` is negation. `/` and `mod` are binary. `<`, `<=`, `>`, `>=` compare same-type numerics/bools; `=` and `!=` also compare `str` by content through `risp_str_eq`. `and`/`or` short-circuit. `not` is unary.
- Data types: `(struct Name [field: T ...])`, `(enum Name Variant ...)`, `(field e f)`, and exhaustive `(match e (Variant binder) ...)`. Match arms are `(UnitVariant body)` or `(PayloadVariant binder body)`; missing/duplicate arms and binding mismatches are errors.
- Ownership/reference runtime: `(Rc T)` via `(rc e)`, `rc-clone`, `downgrade`, `upgrade`, `rc-is-null`; `(borrow x)` produces `(Ref T)` for a local `Named` variable. Shared references are allowed as function parameters, but `(Ref T)` cannot be returned, stored in ADT fields, or placed in globals, and cannot be moved out of.
- Traits/impls: `(trait Name (method [self ...] -> T)*)` and `(impl Trait for Ty (method [self ...] -> T body)*)`. Dispatch is static. Method names are global across traits and must be unique; the first parameter must be bare `self`.
- Generics: `(defn f [T] [x: T] -> T ...)` and trait-bounded `(defn f [T: Trait] ...)`. Type parameters come before value parameters; calls are monomorphized in typeck and cached deterministically. Generic `struct`/`enum` definitions are not supported.
- Macros: `(defmacro name [params] template)`, expanded before typeck. Expansion is hygiene-aware for template-introduced `let`/`match` binders; arguments are expanded first, and `set!` macro targets must resolve to a variable.
- Modules: optional first `(module name)`; `(import name)` loads same-directory `name.rsp` (then entry-directory `name.rsp` if needed), prefixes imported globals with `name/`, rejects cycles/name mismatches, and is available in normal builds but not the REPL.
- FFI: `(extern "C" name [params] -> ret)` for C ABI calls; `str` maps to C strings at the boundary.
- Memory model: `Named`, `(Box T)`, and `(Vec T)` are move types (moved locals are zeroed; use after move is a `TypeError`). Numerics, `bool`, `Array`, `str`, `(Rc T)`, `(Weak T)`, and `unit` are Copy-like; using `str`/`Rc`/`Weak` retains/runs reference-count operations. Ownership tracking uses `is_move_type` plus per-local `moved` flags, with drop/retain handled in codegen. There are no lifetimes and no GC.
- Current limits: `Vec` elements are `i32` only in the MVP; arrays are local values and cannot appear in function signatures; no closures; no generic structs/enums; no trait objects/dynamic dispatch; `str` has equality but no ordering; modules have no search-path extension or re-exports.

## Architecture & Data Flow

Normal compilation path (`src/main.rs`):

```
.rsp
  → lexer::lex
  → parser::parse (S-expressions → AST)
  → resolve::resolve (module/import, qualified-name prefixing)
  → macroexpand::expand (collect/remove defmacro, hygienic expansion)
  → typeck::TypeCk::check (types, ownership/borrows, trait/impl validation, generic monomorphization)
  → codegen::Codegen::compile_program (LLVM IR, drop/retain, self-TCO, recursive drop functions)
  → module.verify()
  → object file
  → cc link with runtime/risp_rt.c → native executable
```

- `src/builtins.rs` is the single source of truth for call-form builtins: `BUILTINS` stores `name`, `arity`, `operands`, and `lowering`, consumed by typeck (operand checking), codegen (IR lowering), and macroexpand (collision checks). `SPECIAL_FORMS` lists parser/AST-recognized form heads; special forms are not builtin table entries.
- Diagnostics flow: frontend errors use `LexError`/`ParseError` wrapped in `FrontendError`; each later stage has its own thiserror enum (`ResolveError`, `MacroError`, `TypeError` shared by type checking and ownership checks; `CodegenError::{Llvm, Internal}`). `src/diagnostic.rs` renders rustc-style `error:` headers, file:line:col, and caret spans from byte offsets. Columns are byte-based and assume ASCII outside string literals for caret alignment.
- The REPL is a separate execution path in `src/repl.rs`: it accumulates definition source in a `Session`, re-parses/rechecks the accumulated program, and evaluates expressions by wrapping them in `(defn __risp_repl_main [] -> i32 (do (println <input>) 0))`. It JITs through inkwell's `ExecutionEngine` (`OptimizationLevel::None`), calls `Target::initialize_native`, and maps libc/runtime symbols into the engine with `add_global_mapping`. Runtime symbols are retained via the static runtime library built by `build.rs`. Commands: `:help`/`:h`, `:clear`, `:defs`, `:quit`/`:q`/`:exit`.
- `build.rs` compiles `runtime/risp_rt.c` into a static library with `cc` for JIT host linkage. Native `build`/`run` links the generated object directly with `runtime/risp_rt.c` using `$CC` (default `cc`).

## Key Directories

| Path | Role |
|---|---|
| `src/` | Compiler crate modules (see table below) |
| `runtime/` | C runtime (`risp_rt.c`, `risp_rt.h`): strings, boxes, Vec i32, Rc/Weak |
| `examples/` | Happy-path `.rsp` programs and e2e fixtures; `examples/math.rsp` is a helper module without expectations |
| `examples/errors/` | Diagnostic e2e fixtures with `;;! error_at`/`error_contains` headers |
| `tests/` | Integration harnesses: `examples.rs` (e2e discovery/diagnostics) and `repl.rs` (piped REPL) |
| `build.rs` | Compiles static runtime for JIT host linking and emits rerun-if-changed directives |
| `flake.nix`, `flake.lock`, `.envrc` | Nix dev shell with LLVM 18.1, Rust stable + extensions, cargo tools, lldb |
| `.cargo/config.toml` | Defines `cargo risp` alias → `cargo run --quiet --` |
| `README.md` | Japanese language spec/user docs and roadmap |
| `CLAUDE.md` | Japanese contributor/Claude guidance; some macro wording is older than the current hygienic implementation |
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
cargo test examples_match_expectations
cargo test error_examples_match_diagnostics
cargo test --bin risp              # inline unit tests only
cargo clippy
cargo fmt                          # note: cargo fmt --check currently reports pre-existing diffs
```

Compiler CLI (direct binary or alias):

```sh
cargo risp build <input.rsp> [-o <out>]
cargo risp run <input.rsp>
cargo risp emit-llvm <input.rsp>   # LLVM IR to stdout
cargo risp emit-ast <input.rsp>    # debug AST dump
cargo risp repl
```

- Default output path for `build`/`run` is `<input-stem>` in the current working directory; `-o`/`--output` overrides it.
- Native linking emits a temporary `<output>.o` next to the output path, links it with `runtime/risp_rt.c`, then removes the object on success.
- `$CC` selects the native linker/driver; default is `cc`.
- REPL definitions (`defn`, `def`, `defmacro`, `struct`, `enum`, `extern`, `trait`, `impl`, and syntactically `import`/`module`) persist across inputs; `import` is rejected in the REPL and `module` is stripped. Expressions print their result.

## Code Conventions & Common Patterns

- Add features in pipeline order: lexer (new token only if needed) → parser → AST → resolve (if names/modules are affected) → macroexpand (if macros can generate it) → typeck (update `is_move_type` for new move types and all validation) → codegen (drop/retain/TCO and extern declarations) → runtime if heap-backed → REPL symbol mapping if runtime functions change → e2e fixtures. Match the existing hand-written recursive-descent/byte-offset style and `thiserror` error enums.
- Builtin changes: add/update the `Builtin` entry in `src/builtins.rs` (`Arity`, `Operands`, `Lowering`), handle the `Operands` variant in `typeck::check_builtin_call`, handle the `Lowering` variant in `codegen`, and add runtime/repl mapping when a new C symbol is involved. Special forms belong in `SPECIAL_FORMS` and parser/AST handling, not in `BUILTINS`. Keep `BUILTINS` and `SPECIAL_FORMS` disjoint (there is an inline test).
- Macros: `macroexpand::expand` removes macro definitions before typeck. Macro arguments are expanded before substitution. Template-introduced `let` binders are gensymmed `__risp_macro{counter}_{name}` using sequential scopes; `match` binders get a fresh name per arm. `set!` on a template binder maps to its fresh name; `set!` on a macro argument requires an `ExprKind::Var` (otherwise `MacroError::SetTarget`). Macro names cannot duplicate another macro, shadow builtins (`BuiltinShadow`), or collide with special forms/top-level names (`InvalidName`); duplicate params are `DuplicateParam`; expansion depth is capped (`ExpansionLimit`). Only template-introduced binders are renamed; free identifiers in templates still resolve at the call site.
- Lexer: identifiers are ASCII (`is_ident_start`/`is_ident_continue`, with `/` allowed for qualifiers), strings are decoded char-wise and advance by `len_utf8`, so UTF-8 string literals and escapes are handled without slicing mid-character; stray non-ASCII characters report the actual char and byte offset. Number suffixes must match literal kind: integer literals accept `i32`/`i64`, float literals accept `f32`/`f64`, otherwise `LexError::SuffixMismatch`.
- `str` equality/inequality only: compare `str` with `=`/`!=` (lowered to `risp_str_eq`); ordering comparisons on `str` are rejected with `BadOperand`.
- Traits/impls: validate bare `self` first parameters for both trait and impl methods (`InvalidTraitMethodReceiver`/`InvalidImplMethodReceiver`), reject unknown impl methods (`MethodNotInTrait`), missing trait methods (`MissingImplMethod`), duplicate impls, and method names colliding with builtins/special forms (`TraitMethodNameCollision`). Trait methods are globally unambiguous; calls resolve to mangled impl functions (`mangle_method`).
- Ownership/memory invariants: keep typeck's move rules and codegen's `is_move_type`/`needs_drop`/`emit_drop`/`emit_retain`/`store_owned`/`load_owned` synchronized. Move types are taken on consuming use (alloca zeroed); Copy references to `str`/`Rc`/`Weak` retain (Weak uses `risp_weak_from`), and drops release/dec strong/weak counts as applicable. Recursive named types use generated drop functions to avoid compile-time recursion. Keep codegen extern declarations, `runtime/risp_rt.{c,h}`, and `repl.rs` extern declarations/`map_runtime_symbols` in sync.
- Generic instantiation: monomorphize in typeck with deterministic cache keys `(name, type_args)` and `mangle_mono`; append generated `Function`s to the program before codegen. Preserve deterministic naming.
- Diagnostics/errors: include source `Span`s in new error variants and implement `span()` so `main.rs`/`repl.rs` can render carets. Keep diagnostic text stable where tests use `error_contains` substrings.
- Style/git: follow existing Rust 2024 code and Japanese README/CLAUDE prose. Commit only when explicitly requested; commit format `<type>: <概要> - <詳細>` with Japanese summary ≤60 chars (types: `feat`/`fix`/`refactor`/`chore`/`docs`/`build`). Work on small `feat/<name>` branches; PR headings in Japanese: `### 概要`, `### 変更内容`, `### 動作確認`, `### 備考`.

## Important Files

| File | Responsibility |
|---|---|
| `src/main.rs` | CLI (`build`/`run`/`emit-llvm`/`emit-ast`/`repl`), pipeline orchestration, diagnostic rendering, object emission and native `cc` linking |
| `src/builtins.rs` | Builtin metadata table (`Arity`, `Operands`, `Lowering`) and `SPECIAL_FORMS`; shared by typeck/codegen/macroexpand |
| `src/lexer.rs` | Hand-written tokenizer with byte spans, UTF-8 strings, numeric suffixes |
| `src/parser.rs` | Hand-written recursive-descent S-expression parser; top-level forms and expression special forms |
| `src/ast.rs` | `Type`, `ExprKind`, `TopLevel`, spans; `Expr.ty` filled by typeck |
| `src/resolve.rs` | Single-file modules, same-dir import loading/search, prefixing, cycle/name checks, REPL preparation |
| `src/macroexpand.rs` | `defmacro` collection/removal, argument-first expansion, hygienic binder renaming, `MacroError` |
| `src/typeck.rs` | Type checking, ownership/move tracking, trait/impl validation, generic monomorphization, `TypeError` |
| `src/codegen.rs` | Largest module: LLVM IR generation, runtime declarations, drop/retain, recursive drop functions, self-TCO, `CodegenError` |
| `src/repl.rs` | Session accumulation, multiline balance, JIT execution, command handling, runtime symbol mapping |
| `src/diagnostic.rs` | Byte-offset location calculation and rustc-style caret rendering |
| `runtime/risp_rt.c`, `runtime/risp_rt.h` | C runtime for `str`, `Box`, `Vec i32`, generic `Rc`/`Weak`; reference counting and allocation |
| `build.rs` | `cc` build of static `risp_rt` library and rerun triggers for runtime changes |
| `tests/examples.rs` | Discovers and runs happy/error examples from `;;!` headers |
| `tests/repl.rs` | Spawns `risp repl` with piped stdin and checks session behavior |
| `examples/*.rsp`, `examples/errors/*.rsp` | Feature and diagnostic fixtures |
| `Cargo.toml`, `Cargo.lock` | Crate metadata, pinned dependency graph, aliases live in `.cargo/config.toml` |
| `flake.nix`, `flake.lock`, `.envrc` | Reproducible Nix toolchain/LLVM environment |
| `README.md`, `CLAUDE.md` | Japanese user docs and contributor/AI notes; verify current behavior against source when wording disagrees |

## Runtime/Tooling Preferences

- Rust-only implementation: no JavaScript or Python tooling/scripts are part of the project.
- Nix flake provides Rust stable (with `rust-src`, `rust-analyzer`, `clippy`, `rustfmt`, `llvm-tools-preview`), LLVM 18.1 packages, `pkg-config`, `openssl`, `libffi`, `libxml2`, cargo extensions (`cargo-watch`, `cargo-edit`, `cargo-nextest`, `cargo-audit`, `cargo-expand`), `lldb`, and macOS `libiconv`. `.envrc` uses `use flake`; the shell sets `LLVM_SYS_181_PREFIX`.
- Dependencies are intentionally small: `clap` 4 (derive), `inkwell` 0.9 (`llvm18-1`), `thiserror` 2; build dependency `cc` 1. `Cargo.lock` is committed. LLVM is hard-pinned to 18.1 through inkwell/llvm-sys; do not assume another LLVM version works.
- Runtime behavior: `str` is refcounted (`risp_str_*`), `Box` allocates/frees through `risp_box_*` (allocation aborts on OOM), `Vec i32` uses `risp_vec_i32_*`, and `Rc`/`Weak` share a header with strong/weak counts (`risp_rc_*`, `risp_weak_*`). `Rc` payload drop occurs on strong reaching zero, then `risp_rc_after_payload_drop` releases the weak count.
- `.gitignore` ignores `/target`, `.direnv/`, `.claude/`, Nix `result*`, `.o` files, and a set of legacy example binaries. Do not commit generated executables/objects. No CI is configured.

## Testing & QA

- Standard Rust test harness with inline `#[cfg(test)] mod tests` modules. Current unit coverage: `lexer.rs`, `parser.rs`, `resolve.rs`, `macroexpand.rs`, `repl.rs`, `diagnostic.rs`, `builtins.rs`, `typeck.rs`; `codegen.rs` currently has no inline tests.
- E2E happy path (`tests/examples.rs::examples_match_expectations`): discovers direct `examples/*.rsp` files (not subdirectories), builds with `risp build <file> -o <tmp>/<stem>`, runs it, and checks headers. `;;! stdout: <line>` is repeatable and compared line-by-line starting at line 1 (extra actual stdout lines beyond declared expectations are not checked); `;;! exit: <code>` checks the process exit code. Files with neither header are skipped silently (used for helper modules such as `examples/math.rsp`).
- E2E error path (`tests/examples.rs::error_examples_match_diagnostics`): discovers direct `examples/errors/*.rsp` files, requires `risp build` to fail, checks stderr contains `:<line>:<col>` for `;;! error_at: <line>:<col>`, and checks every `;;! error_contains: <substring>`. Files with no error expectations are skipped.
- Both e2e suites use fixed temp directories (`/tmp/risp-e2e` and `/tmp/risp-e2e-err`), clearing and recreating them at test start; avoid parallelizing two separate test processes that reuse those paths concurrently.
- `tests/repl.rs` spawns the built binary with piped stdin, verifies `; ok`, expression output, and runtime operations (`str-concat`, `str-len`, string equality, `Box`, `Vec`, `Rc`/`Weak`).
- To add e2e coverage, create a new `.rsp` directly under `examples/` (happy path, include `;;! stdout:` and/or `;;! exit:`) or `examples/errors/` (failure, include `;;! error_at:` and/or `;;! error_contains:`). Keep one feature per file, follow existing header/comment style, and avoid nested directories or files without headers when you expect the harness to run them. Error fixtures currently cover lexer/parser issues, type errors, ownership, FFI, modules, generics, traits, and macro errors.
- There is no coverage threshold and no CI. Use `cargo test` for the full local check, or the targeted commands above while iterating. `cargo fmt --check` currently fails due to pre-existing formatting differences across the repository; do not mix unrelated reformatting into a change unless requested.
