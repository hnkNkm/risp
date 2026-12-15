//! Interactive REPL backed by LLVM JIT (`ExecutionEngine`).

use crate::ast::{Program, TopLevel};
use crate::codegen::Codegen;
use crate::diagnostic::{Loc, render};
use crate::macroexpand;
use crate::parser::{self, FrontendError};
use crate::resolve;
use crate::typeck::{self, TypeCk};
use inkwell::OptimizationLevel;
use inkwell::context::Context;
use inkwell::execution_engine::{ExecutionEngine, JitFunction};
use inkwell::module::Module;
use inkwell::targets::{InitializationConfig, Target};
use std::ffi::c_void;
use std::io::{self, BufRead, Write};

const REPL_MAIN: &str = "repl-main";

// External symbols referenced by JIT-compiled code. Their addresses are mapped
// into the ExecutionEngine by `map_runtime_symbols`; referencing them here also
// forces the linker to retain the static runtime library symbols.
unsafe extern "C" {
    fn puts(s: *const i8) -> i32;
    fn printf(format: *const i8, ...) -> i32;

    fn risp_str_from_cstr(s: *const i8) -> *mut c_void;
    fn risp_str_retain(s: *mut c_void) -> *mut c_void;
    fn risp_str_release(s: *mut c_void);
    fn risp_str_concat(a: *mut c_void, b: *mut c_void) -> *mut c_void;
    fn risp_str_len(s: *mut c_void) -> i32;
    fn risp_str_cstr(s: *mut c_void) -> *const i8;
    fn risp_str_eq(a: *mut c_void, b: *mut c_void) -> i32;
    fn risp_array_bounds_fail(idx: i32, len: i32);
    fn risp_arith_fail(kind: i32);
    fn risp_f64_to_i32(x: f64) -> i32;
    fn risp_f64_to_i64(x: f64) -> i64;
    fn risp_f32_to_i32(x: f32) -> i32;
    fn risp_f32_to_i64(x: f32) -> i64;
    fn fmod(x: f64, y: f64) -> f64;
    fn fmodf(x: f32, y: f32) -> f32;

    fn risp_box_alloc(size: usize) -> *mut c_void;
    fn risp_box_free(p: *mut c_void);

    fn risp_vec_i32_new() -> *mut c_void;
    fn risp_vec_i32_push(v: *mut c_void, x: i32);
    fn risp_vec_i32_get(v: *mut c_void, idx: i32) -> i32;
    fn risp_vec_i32_len(v: *mut c_void) -> i32;
    fn risp_vec_i32_free(v: *mut c_void);

    fn risp_rc_alloc(payload_size: usize) -> *mut c_void;
    fn risp_rc_retain(payload: *mut c_void) -> *mut c_void;
    fn risp_rc_release_strong(payload: *mut c_void) -> i32;
    fn risp_rc_after_payload_drop(payload: *mut c_void);
    fn risp_weak_from(payload: *mut c_void) -> *mut c_void;
    fn risp_weak_upgrade(payload: *mut c_void) -> *mut c_void;
    fn risp_weak_release(payload: *mut c_void);
}

pub fn run() -> Result<(), String> {
    println!("Risp REPL (JIT). Type :help for commands, :quit to exit.");
    let mut session = Session::new();
    let stdin = io::stdin();
    let mut stdout = io::stdout();
    let mut buf = String::new();

    loop {
        let prompt = if buf.is_empty() { "risp> " } else { "....> " };
        write!(stdout, "{prompt}").map_err(plain)?;
        stdout.flush().map_err(plain)?;

        let mut line = String::new();
        let n = stdin.lock().read_line(&mut line).map_err(plain)?;
        if n == 0 {
            // EOF
            println!();
            break;
        }

        let trimmed = line.trim();
        if buf.is_empty() {
            match trimmed {
                "" => continue,
                ":q" | ":quit" | ":exit" => break,
                ":help" | ":h" => {
                    print_help();
                    continue;
                }
                ":clear" => {
                    session.clear();
                    println!("; cleared");
                    continue;
                }
                ":defs" => {
                    if session.defs.is_empty() {
                        println!("; (no definitions)");
                    } else {
                        for d in &session.defs {
                            println!("{d}");
                        }
                    }
                    continue;
                }
                _ => {}
            }
        }

        buf.push_str(&line);
        if paren_balance(&buf) > 0 {
            continue;
        }
        if paren_balance(&buf) < 0 {
            eprintln!("error: unmatched closing parenthesis");
            buf.clear();
            continue;
        }

        let input = buf.trim().to_string();
        buf.clear();
        if input.is_empty() {
            continue;
        }

        match session.eval(&input) {
            Ok(msg) => {
                if !msg.is_empty() {
                    println!("{msg}");
                }
            }
            Err(e) => eprint!("{e}"),
        }
    }
    Ok(())
}

fn print_help() {
    println!(
        "; Commands:\n\
         ;   :help / :h     show this help\n\
         ;   :quit / :q     exit\n\
         ;   :clear         drop accumulated definitions\n\
         ;   :defs          show accumulated definitions\n\
         ; Definitions (`defn` / `def` / `defmacro` / `struct` / `enum` / `extern` / `trait` / `impl`) persist across inputs.\n\
         ; Other expressions are JIT-evaluated and printed."
    );
}

struct Session {
    /// Accumulated top-level definition source (defn / def).
    defs: Vec<String>,
}

impl Session {
    fn new() -> Self {
        Self { defs: Vec::new() }
    }

    fn clear(&mut self) {
        self.defs.clear();
    }

    fn eval(&mut self, input: &str) -> Result<String, String> {
        if is_definition(input) {
            self.eval_definition(input)
        } else {
            self.eval_expression(input)
        }
    }

    fn eval_definition(&mut self, input: &str) -> Result<String, String> {
        let mut trial = self.defs.clone();
        trial.push(input.to_string());
        let src = trial.join("\n");
        let mut prog = parser::parse(&src).map_err(|e| render_frontend("<repl>", &src, &e))?;
        resolve::prepare_repl(&mut prog).map_err(|e| plain(e))?;
        macroexpand::expand(&mut prog).map_err(|e| render_macro("<repl>", &src, &e))?;
        let mut tyck = TypeCk::new();
        tyck.check_ex(&mut prog, false)
            .map_err(|e| render_typeck("<repl>", &src, &e))?;
        self.defs = trial;
        Ok("; ok".into())
    }

    fn eval_expression(&mut self, input: &str) -> Result<String, String> {
        // Ensure the fragment parses as an expression before wrapping.
        let _ = parser::parse_expr_src(input).map_err(|e| render_frontend("<repl>", input, &e))?;

        let mut parts = self.defs.clone();
        parts.push(format!(
            "(defn {REPL_MAIN} [] -> i32 (do (println {input}) 0))"
        ));
        let src = parts.join("\n");
        let mut prog = parser::parse(&src).map_err(|e| render_frontend("<repl>", &src, &e))?;
        // Pick a fresh, non-reserved name for the synthetic wrapper so it can
        // never collide with user definitions (and is not rejected as an
        // internal `__`/`risp_` name by typeck).
        let mut repl_main = REPL_MAIN.to_string();
        let mut suffix = 0u64;
        while user_defined_name_taken(&prog, &repl_main) {
            suffix += 1;
            repl_main = format!("{REPL_MAIN}-{suffix}");
        }
        if let Some(TopLevel::Function(f)) = prog.items.last_mut() {
            f.name = repl_main.clone();
        }
        resolve::prepare_repl(&mut prog).map_err(|e| plain(e))?;
        macroexpand::expand(&mut prog).map_err(|e| render_macro("<repl>", &src, &e))?;
        let mut tyck = TypeCk::new();
        tyck.check_ex(&mut prog, false)
            .map_err(|e| render_typeck("<repl>", &src, &e))?;
        jit_call(&prog, &tyck, &repl_main)?;
        Ok(String::new())
    }
}

/// Whether `name` is claimed by a user top-level item (ignoring the synthetic
/// wrapper appended as the last item of the REPL expression program).
fn user_defined_name_taken(prog: &Program, name: &str) -> bool {
    let Some((_, items)) = prog.items.split_last() else {
        return false;
    };
    items.iter().any(|it| match it {
        TopLevel::Function(f) => f.name == name,
        TopLevel::GenericFunction(g) => g.name == name,
        TopLevel::Const(c) => c.name == name,
        TopLevel::Struct(s) => s.name == name,
        TopLevel::Enum(e) => {
            e.name == name || e.variants.iter().any(|v| v.name == name)
        }
        TopLevel::Extern(e) => e.name == name,
        TopLevel::Trait(t) => {
            t.name == name || t.methods.iter().any(|m| m.name == name)
        }
        TopLevel::Impl(ib) => ib.methods.iter().any(|m| m.name == name),
        TopLevel::DefMacro(m) => m.name == name,
        TopLevel::Module { .. } | TopLevel::Import { .. } => false,
    })
}

/// JIT-compile `prog` and call `fn_name` (`[] -> i32`).
fn jit_call(prog: &Program, tyck: &TypeCk, fn_name: &str) -> Result<i32, String> {
    Target::initialize_native(&InitializationConfig::default()).map_err(plain)?;
    let context = Context::create();
    let mut cg = Codegen::new(&context, "risp_repl");
    cg.compile_program(prog, tyck).map_err(plain)?;
    cg.module.verify().map_err(|e| plain(e.to_string()))?;
    let module = cg.into_module();
    let ee = module
        .create_jit_execution_engine(OptimizationLevel::None)
        .map_err(|e| plain(e.to_string()))?;
    map_runtime_symbols(&ee, &module);

    type ReplMainFn = unsafe extern "C" fn() -> i32;
    let f: JitFunction<ReplMainFn> = unsafe {
        ee.get_function(fn_name)
            .map_err(|e| plain(format!("JIT: missing {fn_name}: {e}")))?
    };
    let code = unsafe { f.call() };
    Ok(code)
}

/// Resolve the host-linked libc/runtime functions called by JIT-compiled IR.
fn map_runtime_symbols<'ctx>(ee: &ExecutionEngine<'ctx>, module: &Module<'ctx>) {
    let map = |name: &str, address: usize| {
        if let Some(function) = module.get_function(name) {
            ee.add_global_mapping(&function, address);
        }
    };
    map("puts", puts as *const () as usize);
    map("printf", printf as *const () as usize);

    map("risp_str_from_cstr", risp_str_from_cstr as *const () as usize);
    map("risp_str_retain", risp_str_retain as *const () as usize);
    map("risp_str_release", risp_str_release as *const () as usize);
    map("risp_str_concat", risp_str_concat as *const () as usize);
    map("risp_str_len", risp_str_len as *const () as usize);
    map("risp_str_cstr", risp_str_cstr as *const () as usize);
    map("risp_str_eq", risp_str_eq as *const () as usize);
    map(
        "risp_array_bounds_fail",
        risp_array_bounds_fail as *const () as usize,
    );
    map("risp_arith_fail", risp_arith_fail as *const () as usize);
    map("risp_f64_to_i32", risp_f64_to_i32 as *const () as usize);
    map("risp_f64_to_i64", risp_f64_to_i64 as *const () as usize);
    map("risp_f32_to_i32", risp_f32_to_i32 as *const () as usize);
    map("risp_f32_to_i64", risp_f32_to_i64 as *const () as usize);
    map("fmod", fmod as *const () as usize);
    map("fmodf", fmodf as *const () as usize);

    map("risp_box_alloc", risp_box_alloc as *const () as usize);
    map("risp_box_free", risp_box_free as *const () as usize);

    map("risp_vec_i32_new", risp_vec_i32_new as *const () as usize);
    map("risp_vec_i32_push", risp_vec_i32_push as *const () as usize);
    map("risp_vec_i32_get", risp_vec_i32_get as *const () as usize);
    map("risp_vec_i32_len", risp_vec_i32_len as *const () as usize);
    map("risp_vec_i32_free", risp_vec_i32_free as *const () as usize);

    map("risp_rc_alloc", risp_rc_alloc as *const () as usize);
    map("risp_rc_retain", risp_rc_retain as *const () as usize);
    map(
        "risp_rc_release_strong",
        risp_rc_release_strong as *const () as usize,
    );
    map(
        "risp_rc_after_payload_drop",
        risp_rc_after_payload_drop as *const () as usize,
    );
    map("risp_weak_from", risp_weak_from as *const () as usize);
    map("risp_weak_upgrade", risp_weak_upgrade as *const () as usize);
    map("risp_weak_release", risp_weak_release as *const () as usize);
}

fn is_definition(src: &str) -> bool {
    let t = src.trim_start();
    t.starts_with("(defn")
        || t.starts_with("(defmacro")
        || t.starts_with("(def ")
        || t.starts_with("(def\t")
        || t.starts_with("(def\n")
        || t.starts_with("(struct")
        || t.starts_with("(enum")
        || t.starts_with("(extern")
        || t.starts_with("(trait")
        || t.starts_with("(impl")
        || t.starts_with("(import")
        || t.starts_with("(module")
}

/// Net open paren/bracket count. Ignores contents of string literals.
fn paren_balance(s: &str) -> i32 {
    let mut bal = 0i32;
    let mut in_str = false;
    let mut escape = false;
    for c in s.chars() {
        if in_str {
            if escape {
                escape = false;
                continue;
            }
            match c {
                '\\' => escape = true,
                '"' => in_str = false,
                _ => {}
            }
            continue;
        }
        match c {
            '"' => in_str = true,
            '(' | '[' => bal += 1,
            ')' | ']' => bal -= 1,
            _ => {}
        }
    }
    bal
}

fn plain<E: std::fmt::Display>(e: E) -> String {
    format!("error: {e}\n")
}

fn render_frontend(file: &str, src: &str, e: &FrontendError) -> String {
    match e {
        FrontendError::Lex(le) => render(file, src, Loc::point(le.byte()), &le.to_string()),
        FrontendError::Parse(pe) => match pe.byte() {
            Some(b) => render(file, src, Loc::point(b), &pe.to_string()),
            None => format!("error: {pe}\n  --> {file}\n"),
        },
    }
}

fn render_typeck(file: &str, src: &str, e: &typeck::TypeError) -> String {
    match e.span() {
        Some(s) => render(file, src, Loc::from_span(s), &e.to_string()),
        None => format!("error: {e}\n  --> {file}\n"),
    }
}

fn render_macro(file: &str, src: &str, e: &macroexpand::MacroError) -> String {
    match e.span() {
        Some(s) => render(file, src, Loc::from_span(s), &e.to_string()),
        None => format!("error: {e}\n  --> {file}\n"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paren_balance_basic() {
        assert_eq!(paren_balance("(+ 1 2)"), 0);
        assert_eq!(paren_balance("(+ 1"), 1);
        assert_eq!(paren_balance("(+ 1 2))"), -1);
        assert_eq!(paren_balance(r#"(println "a(b)")"#), 0);
    }

    #[test]
    fn session_defn_then_call() {
        let mut s = Session::new();
        assert_eq!(
            s.eval("(defn add [x: i32, y: i32] -> i32 (+ x y))")
                .unwrap(),
            "; ok"
        );
        // JIT prints "3\n"; we only assert it succeeds (exit 0).
        assert_eq!(s.eval("(add 1 2)").unwrap(), "");
    }

    #[test]
    fn session_expr_only() {
        let mut s = Session::new();
        assert_eq!(s.eval("(+ 10 32)").unwrap(), "");
    }
}
