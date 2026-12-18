//! Interactive REPL backed by LLVM JIT (`ExecutionEngine`).

use crate::ast::{Program, TopLevel};
use crate::codegen::Codegen;
use crate::diagnostic::{Loc, render, render_in_map};
use crate::lexer::Token;
use crate::macroexpand;
use crate::parser::{self, FrontendError};
use crate::resolve::{self, ResolveOptions};
use crate::sourcemap::SourceMap;
use crate::typeck::{self, TypeCk};
use inkwell::OptimizationLevel;
use inkwell::context::Context;
use inkwell::execution_engine::{ExecutionEngine, JitFunction};
use inkwell::module::Module;
use inkwell::targets::{InitializationConfig, Target};
use std::collections::HashSet;
use std::ffi::c_void;
use std::io::{self, BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};

const REPL_MAIN: &str = "repl-main";

// External symbols referenced by JIT-compiled code. Their addresses are mapped
// into the ExecutionEngine by `map_runtime_symbols`; referencing them here also
// forces the linker to retain the static runtime library symbols.
unsafe extern "C" {
    fn puts(s: *const i8) -> i32;
    fn printf(format: *const i8, ...) -> i32;
    fn fflush(stream: *mut c_void) -> i32;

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
    fn risp_i32_to_str(v: i32) -> *mut c_void;
    fn risp_i64_to_str(v: i64) -> *mut c_void;
    fn risp_f32_to_str(v: f32) -> *mut c_void;
    fn risp_f64_to_str(v: f64) -> *mut c_void;
    fn fmod(x: f64, y: f64) -> f64;
    fn fmodf(x: f32, y: f32) -> f32;

    fn risp_box_alloc(size: usize) -> *mut c_void;
    fn risp_box_free(p: *mut c_void);

    fn risp_vec_new(elem_size: usize) -> *mut c_void;
    fn risp_vec_push_slot(v: *mut c_void) -> *mut c_void;
    fn risp_vec_get_ptr(v: *mut c_void, idx: i32) -> *mut c_void;
    fn risp_vec_pop_ptr(v: *mut c_void) -> *mut c_void;
    fn risp_vec_len(v: *mut c_void) -> i32;
    fn risp_vec_free_raw(v: *mut c_void);

    fn risp_rc_alloc(payload_size: usize) -> *mut c_void;
    fn risp_rc_retain(payload: *mut c_void) -> *mut c_void;
    fn risp_rc_release_strong(payload: *mut c_void) -> i32;
    fn risp_rc_after_payload_drop(payload: *mut c_void);
    fn risp_weak_from(payload: *mut c_void) -> *mut c_void;
    fn risp_weak_upgrade(payload: *mut c_void) -> *mut c_void;
    fn risp_weak_release(payload: *mut c_void);
    fn risp_rc_null_fail();
}

pub fn run(options: ResolveOptions) -> Result<(), String> {
    let worker = std::env::current_exe()
        .map_err(|e| plain(format!("could not resolve REPL worker executable: {e}")))?;
    println!("Risp REPL (JIT). Type :help for commands, :quit to exit.");
    let mut session = Session::with_worker(options, worker);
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
            // EOF with an unfinished expression must not be silently dropped.
            println!();
            let unfinished = buf.trim();
            if !unfinished.is_empty() && !is_trivia_only(unfinished) {
                let err = FrontendError::Parse(parser::ParseError::UnexpectedEof);
                return Err(render_frontend("<repl>", unfinished, &err));
            }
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
                            println!("{}", d.source);
                        }
                    }
                    continue;
                }
                _ => {}
            }
        }

        buf.push_str(&line);
        let balance = paren_balance(&buf);
        if balance > 0 {
            continue;
        }
        if balance < 0 {
            eprintln!("error: unmatched closing parenthesis");
            buf.clear();
            continue;
        }
        if is_trivia_only(&buf) {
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

/// Entry point for a per-expression worker subprocess. Reads the complete
/// definitions + wrapper source from stdin, validates it, runs the synthetic
/// main function, and exits with the result status.
pub fn run_worker(options: ResolveOptions) -> Result<(), String> {
    let fn_name = std::env::var("RISP_REPL_WORKER_FN")
        .map_err(|_| plain("RISP_REPL_WORKER_FN is not set"))?;
    let mut src = String::new();
    io::stdin().read_to_string(&mut src).map_err(plain)?;
    let mut prog = parser::parse(&src).map_err(|e| render_frontend("<repl>", &src, &e))?;
    let mut sources = SourceMap::with_entry("<repl>", &src);
    resolve::prepare_repl_with_sources(&mut prog, &options, &mut sources)
        .map_err(|e| resolve::render_error_map(&sources, &e))?;
    macroexpand::expand(&mut prog).map_err(|e| render_macro(&sources, &e))?;
    let mut tyck = TypeCk::new();
    tyck.check_ex(&mut prog, false)
        .map_err(|e| render_typeck(&sources, &e))?;
    jit_call(&prog, &tyck, &fn_name)?;
    Ok(())
}

fn print_help() {
    println!(
        "; Commands:\n\
         ;   :help / :h     show this help\n\
         ;   :quit / :q     exit\n\
         ;   :clear         drop accumulated definitions\n\
         ;   :defs          show accumulated definitions\n\
         ; Definitions (`defn` / `def` / `defmacro` / `struct` / `enum` / `extern` / `trait` / `impl` / `import` / `reexport`) persist across inputs.\n\
         ; Other expressions are JIT-evaluated and printed."
    );
}

/// Identity of a definition for REPL last-wins redefinition.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum DefKey {
    /// A global name (function, const, type, variant, trait method, macro, or
    /// an explicit re-export alias/item).
    Global(String),
    /// A trait implementation, keyed by trait and target type.
    Impl(String, String),
    /// An imported module.
    Import(String),
    /// A module-wide `(reexport mod)` form.
    ReexportModule(String),
    /// A `(module name)` declaration.
    Module(String),
}

#[derive(Debug, Clone)]
struct DefinitionEntry {
    source: String,
    keys: Vec<DefKey>,
    /// Bare top-level aliases introduced by re-exports in the active session.
    claimed_aliases: Vec<String>,
}

/// One user-visible source segment inside the synthetic REPL buffer.
#[derive(Debug, Clone)]
struct SourceSegment {
    name: &'static str,
    src: String,
    base: usize,
}

/// Source map for a REPL trial: definitions and the user input are registered
/// at their physical offsets in the concatenated buffer, while imported module
/// files are appended after the full buffer is reserved.
struct ReplSources {
    map: SourceMap,
    segments: Vec<SourceSegment>,
    full_len: usize,
    /// Segment to use for diagnostics landing in synthetic wrapper text.
    fallback: Option<usize>,
}

impl ReplSources {
    fn from_segments(
        segments: Vec<SourceSegment>,
        full_len: usize,
        fallback: Option<usize>,
    ) -> Self {
        let mut map = SourceMap::new();
        for seg in &segments {
            map.add_at(seg.name, seg.src.clone(), seg.base);
        }
        map.reserve_to(full_len);
        Self {
            map,
            segments,
            full_len,
            fallback,
        }
    }

    fn locate_segment(&self, offset: usize) -> Option<(&SourceSegment, usize)> {
        self.segments.iter().find_map(|seg| {
            if offset >= seg.base && offset <= seg.base + seg.src.len() {
                Some((seg, offset - seg.base))
            } else {
                None
            }
        })
    }

    fn render_loc(&self, loc: Loc, message: &str) -> String {
        if let Some((seg, local)) = self.locate_segment(loc.start) {
            let width = loc.end.saturating_sub(loc.start);
            let end = local.saturating_add(width).min(seg.src.len());
            return render(seg.name, &seg.src, Loc { start: local, end }, message);
        }
        if loc.start <= self.full_len
            && let Some(idx) = self.fallback
        {
            let seg = &self.segments[idx];
            let local = loc.start.saturating_sub(seg.base).min(seg.src.len());
            let width = loc.end.saturating_sub(loc.start);
            let end = local.saturating_add(width).min(seg.src.len());
            return render(seg.name, &seg.src, Loc { start: local, end }, message);
        }
        render_in_map(&self.map, loc, message)
    }

    fn render_frontend(&self, full_src: &str, e: &FrontendError) -> String {
        let loc = match e {
            FrontendError::Lex(le) => Loc::point(le.byte()),
            FrontendError::Parse(pe) => pe
                .byte()
                .map(Loc::point)
                .unwrap_or_else(|| Loc::eof(full_src)),
        };
        self.render_loc(loc, &e.to_string())
    }

    fn render_resolve(&self, e: &resolve::ResolveError) -> String {
        match e.span() {
            Some(span) => self.render_loc(Loc::from_span(span), &e.to_string()),
            None => resolve::render_error_map(&self.map, e),
        }
    }

    fn render_macro(&self, e: &macroexpand::MacroError) -> String {
        match e.span() {
            Some(span) => self.render_loc(Loc::from_span(span), &e.to_string()),
            None => format!(
                "error: {e}\n  --> {}\n",
                self.map.entry_name().unwrap_or("<unknown>")
            ),
        }
    }

    fn render_typeck(&self, e: &typeck::TypeError) -> String {
        match e.span() {
            Some(span) => self.render_loc(Loc::from_span(span), &e.to_string()),
            None => format!(
                "error: {e}\n  --> {}\n",
                self.map.entry_name().unwrap_or("<unknown>")
            ),
        }
    }
}

/// A validated expression evaluation plan. `prog`/`tyck` are used in-process
/// when no worker is configured; `source` is sent to the worker subprocess.
struct EvalPlan {
    source: String,
    prog: Program,
    tyck: TypeCk,
    fn_name: String,
}

struct Session {
    /// Accumulated top-level definitions with their redefinition keys.
    defs: Vec<DefinitionEntry>,
    /// Module search options (CLI -I plus RISP_PATH) used for imports.
    options: ResolveOptions,
    /// Executable used to evaluate expressions in a crash-isolating worker.
    worker: Option<PathBuf>,
}

impl Session {
    #[cfg(test)]
    fn new(options: ResolveOptions) -> Self {
        Self {
            defs: Vec::new(),
            options,
            worker: None,
        }
    }

    fn with_worker(options: ResolveOptions, worker: PathBuf) -> Self {
        Self {
            defs: Vec::new(),
            options,
            worker: Some(worker),
        }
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

    fn claimed_names(&self) -> HashSet<String> {
        let mut claimed: HashSet<String> = self
            .defs
            .iter()
            .flat_map(|entry| entry.keys.iter())
            .filter_map(|key| match key {
                DefKey::Global(name) => Some(name.clone()),
                _ => None,
            })
            .collect();
        for entry in &self.defs {
            claimed.extend(entry.claimed_aliases.iter().cloned());
        }
        claimed
    }

    fn fresh_repl_main(&self) -> String {
        let claimed = self.claimed_names();
        let mut name = REPL_MAIN.to_string();
        let mut suffix = 0u64;
        while claimed.contains(&name) {
            suffix += 1;
            name = format!("{REPL_MAIN}-{suffix}");
        }
        name
    }

    fn eval_definition(&mut self, input: &str) -> Result<String, String> {
        // Parse the fragment alone to find the keys it defines; syntax errors
        // are reported against the input itself.
        let parsed = parser::parse(input).map_err(|e| render_frontend("<repl>", input, &e))?;
        let keys = collect_def_keys(&parsed);
        let new_entry = DefinitionEntry {
            source: input.to_string(),
            keys,
            claimed_aliases: Vec::new(),
        };
        let mut trial: Vec<DefinitionEntry> = self
            .defs
            .iter()
            .filter(|entry| !entry.keys.iter().any(|key| new_entry.keys.contains(key)))
            .cloned()
            .collect();
        trial.push(new_entry);

        let (src, mut sources) = build_definition_sources(&trial);
        let mut prog = parser::parse(&src).map_err(|e| sources.render_frontend(&src, &e))?;
        let mut aliases = HashSet::new();
        resolve::prepare_repl_with_sources_and_aliases(
            &mut prog,
            &self.options,
            &mut sources.map,
            &mut aliases,
        )
        .map_err(|e| sources.render_resolve(&e))?;
        macroexpand::expand(&mut prog).map_err(|e| sources.render_macro(&e))?;
        let mut tyck = TypeCk::new();
        tyck.check_ex(&mut prog, false)
            .map_err(|e| sources.render_typeck(&e))?;
        // For re-export definitions, resolve the fragment alone to attribute
        // the bare aliases it introduces to this entry. Those aliases become
        // keys (so a later definition of the same name replaces the re-export)
        // and claimed names (so synthetic wrapper names avoid them).
        let mut entry_aliases: HashSet<String> = HashSet::new();
        if parsed
            .items
            .iter()
            .any(|item| matches!(item, TopLevel::Reexport { .. }))
        {
            let mut solo = parsed.clone();
            let mut solo_sources = SourceMap::with_entry("<repl>", input);
            if resolve::prepare_repl_with_sources_and_aliases(
                &mut solo,
                &self.options,
                &mut solo_sources,
                &mut entry_aliases,
            )
            .is_err()
            {
                entry_aliases = aliases;
            }
        }
        if let Some(entry) = trial.last_mut() {
            for alias in &entry_aliases {
                let key = DefKey::Global(alias.clone());
                if !entry.keys.contains(&key) {
                    entry.keys.push(key);
                }
            }
            entry.claimed_aliases = entry_aliases.into_iter().collect();
        }
        self.defs = trial;
        Ok("; ok".into())
    }

    fn eval_expression(&mut self, input: &str) -> Result<String, String> {
        // Ensure the fragment parses as an expression before wrapping.
        let _ = parser::parse_expr_src(input).map_err(|e| render_frontend("<repl>", input, &e))?;

        // Validate a non-printing wrapper first so unit-returning and
        // non-printable expressions are accepted and genuine errors surface.
        let plain = self.prepare_expr(input, false)?;

        // Print the result when it is printable; otherwise run the validated
        // non-printing wrapper for its side effects.
        let plan = match self.prepare_expr(input, true) {
            Ok(print_plan) => print_plan,
            Err(_) => plain,
        };
        match self.worker.as_deref() {
            Some(worker) => self.run_worker_plan(worker, &plan)?,
            None => {
                jit_call(&plan.prog, &plan.tyck, &plan.fn_name)?;
            }
        }
        Ok(String::new())
    }

    /// Build, resolve, macro-expand, and typecheck `input` wrapped in a
    /// synthetic `[] -> i32` main function. With `print_result`, the expression
    /// is passed to `println` so printable values are displayed.
    fn prepare_expr(&self, input: &str, print_result: bool) -> Result<EvalPlan, String> {
        let fn_name = self.fresh_repl_main();
        let (src, mut sources) = build_expr_sources(&self.defs, input, print_result, &fn_name);
        let mut prog = parser::parse(&src).map_err(|e| sources.render_frontend(&src, &e))?;
        resolve::prepare_repl_with_sources(&mut prog, &self.options, &mut sources.map)
            .map_err(|e| sources.render_resolve(&e))?;
        macroexpand::expand(&mut prog).map_err(|e| sources.render_macro(&e))?;
        let mut tyck = TypeCk::new();
        tyck.check_ex(&mut prog, false)
            .map_err(|e| sources.render_typeck(&e))?;
        Ok(EvalPlan {
            source: src,
            prog,
            tyck,
            fn_name,
        })
    }

    fn run_worker_plan(&self, worker: &Path, plan: &EvalPlan) -> Result<(), String> {
        io::stdout().flush().map_err(plain)?;
        let mut cmd = Command::new(worker);
        for dir in &self.options.include_dirs {
            cmd.arg("-I").arg(dir);
        }
        cmd.arg("repl");
        cmd.env("RISP_REPL_WORKER", "1");
        cmd.env("RISP_REPL_WORKER_FN", &plan.fn_name);
        cmd.env_remove("RISP_PATH");
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit());
        let mut child = cmd
            .spawn()
            .map_err(|e| plain(format!("failed to spawn REPL worker: {e}")))?;
        let write_result = match child.stdin.take() {
            Some(mut stdin) => {
                let res = stdin.write_all(plan.source.as_bytes());
                drop(stdin);
                res
            }
            None => Ok(()),
        };
        let status = child
            .wait()
            .map_err(|e| plain(format!("failed to wait for REPL worker: {e}")))?;
        if let Err(e) = write_result
            && e.kind() != io::ErrorKind::BrokenPipe
        {
            return Err(plain(format!(
                "failed to send expression to REPL worker: {e}"
            )));
        }
        worker_status_result(status)
    }
}

fn build_definition_sources(defs: &[DefinitionEntry]) -> (String, ReplSources) {
    let mut src = String::new();
    let mut segments = Vec::new();
    for (i, entry) in defs.iter().enumerate() {
        if i > 0 {
            src.push('\n');
        }
        let base = src.len();
        src.push_str(&entry.source);
        segments.push(SourceSegment {
            name: "<repl>",
            src: entry.source.clone(),
            base,
        });
    }
    let full_len = src.len();
    let sources = ReplSources::from_segments(segments, full_len, None);
    (src, sources)
}

fn build_expr_sources(
    defs: &[DefinitionEntry],
    input: &str,
    print_result: bool,
    fn_name: &str,
) -> (String, ReplSources) {
    let mut src = String::new();
    let mut segments = Vec::new();
    for (i, entry) in defs.iter().enumerate() {
        if i > 0 {
            src.push('\n');
        }
        let base = src.len();
        src.push_str(&entry.source);
        segments.push(SourceSegment {
            name: "<repl>",
            src: entry.source.clone(),
            base,
        });
    }
    if !defs.is_empty() {
        src.push('\n');
    }
    let prefix = if print_result {
        format!("(defn {fn_name} [] -> i32 (do (println ")
    } else {
        format!("(defn {fn_name} [] -> i32 (do ")
    };
    src.push_str(&prefix);
    let input_base = src.len();
    src.push_str(input);
    let input_idx = segments.len();
    segments.push(SourceSegment {
        name: "<repl>",
        src: input.to_string(),
        base: input_base,
    });
    // Start the closing suffix on a new line so a trailing `;` comment in the
    // user expression cannot swallow the wrapper's closing delimiters.
    src.push_str(if print_result { "\n) 0))" } else { "\n 0))" });
    let full_len = src.len();
    let sources = ReplSources::from_segments(segments, full_len, Some(input_idx));
    (src, sources)
}

fn collect_def_keys(prog: &Program) -> Vec<DefKey> {
    let mut keys = Vec::new();
    for item in &prog.items {
        match item {
            TopLevel::Function(f) => keys.push(DefKey::Global(f.name.clone())),
            TopLevel::GenericFunction(g) => keys.push(DefKey::Global(g.name.clone())),
            TopLevel::Const(c) => keys.push(DefKey::Global(c.name.clone())),
            TopLevel::Extern(e) => keys.push(DefKey::Global(e.name.clone())),
            TopLevel::Struct(s) => keys.push(DefKey::Global(s.name.clone())),
            TopLevel::Enum(e) => {
                keys.push(DefKey::Global(e.name.clone()));
                for variant in &e.variants {
                    keys.push(DefKey::Global(variant.name.clone()));
                }
            }
            TopLevel::Trait(t) => {
                keys.push(DefKey::Global(t.name.clone()));
                for method in &t.methods {
                    keys.push(DefKey::Global(method.name.clone()));
                }
            }
            TopLevel::DefMacro(m) => keys.push(DefKey::Global(m.name.clone())),
            TopLevel::Impl(ib) => {
                keys.push(DefKey::Impl(ib.trait_name.clone(), ib.for_ty.to_string()))
            }
            TopLevel::Import { name, .. } => keys.push(DefKey::Import(name.clone())),
            TopLevel::Reexport { target, alias, .. } => {
                if let Some((_, item)) = target.split_once('/')
                    && !item.contains('/')
                {
                    let short = alias.as_deref().unwrap_or(item);
                    keys.push(DefKey::Global(short.to_string()));
                } else {
                    keys.push(DefKey::ReexportModule(target.clone()));
                }
            }
            TopLevel::Module { name, .. } => keys.push(DefKey::Module(name.clone())),
        }
    }
    keys
}

fn worker_status_result(status: ExitStatus) -> Result<(), String> {
    if let Some(code) = status.code() {
        return match code {
            0 => Ok(()),
            1 => Err(String::new()),
            other => Err(plain(format!("REPL worker exited with status {other}"))),
        };
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            let msg = match signal_name(signal) {
                Some(name) => format!("error: evaluation aborted (signal {signal}: {name})"),
                None => format!("error: evaluation aborted (signal {signal})"),
            };
            return Err(format!("{msg}\n"));
        }
    }
    Err(plain(format!(
        "REPL worker terminated abnormally: {status}"
    )))
}

#[cfg(unix)]
pub(crate) fn signal_name(signal: i32) -> Option<&'static str> {
    let sigbus = if cfg!(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    )) {
        10
    } else {
        7
    };
    match signal {
        6 => Some("SIGABRT"),
        11 => Some("SIGSEGV"),
        8 => Some("SIGFPE"),
        4 => Some("SIGILL"),
        9 => Some("SIGKILL"),
        15 => Some("SIGTERM"),
        s if s == sigbus => Some("SIGBUS"),
        _ => None,
    }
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
    // Flush C stdio immediately so `println` output from piped REPL sessions
    // is visible before the worker exits (and before the next prompt).
    let _ = unsafe { fflush(std::ptr::null_mut()) };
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

    map(
        "risp_str_from_cstr",
        risp_str_from_cstr as *const () as usize,
    );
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
    map("risp_i32_to_str", risp_i32_to_str as *const () as usize);
    map("risp_i64_to_str", risp_i64_to_str as *const () as usize);
    map("risp_f32_to_str", risp_f32_to_str as *const () as usize);
    map("risp_f64_to_str", risp_f64_to_str as *const () as usize);
    map("fmod", fmod as *const () as usize);
    map("fmodf", fmodf as *const () as usize);

    map("risp_box_alloc", risp_box_alloc as *const () as usize);
    map("risp_box_free", risp_box_free as *const () as usize);

    map("risp_vec_new", risp_vec_new as *const () as usize);
    map(
        "risp_vec_push_slot",
        risp_vec_push_slot as *const () as usize,
    );
    map("risp_vec_get_ptr", risp_vec_get_ptr as *const () as usize);
    map("risp_vec_pop_ptr", risp_vec_pop_ptr as *const () as usize);
    map("risp_vec_len", risp_vec_len as *const () as usize);
    map("risp_vec_free_raw", risp_vec_free_raw as *const () as usize);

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
    map("risp_rc_null_fail", risp_rc_null_fail as *const () as usize);
}

fn is_definition(src: &str) -> bool {
    let Ok(tokens) = crate::lexer::lex(src) else {
        return false;
    };
    let mut tokens = tokens.iter();
    let Some(first) = tokens.next() else {
        return false;
    };
    if first.tok != Token::LParen {
        return false;
    }
    let Some(head) = tokens.next() else {
        return false;
    };
    matches!(
        &head.tok,
        Token::Ident(name)
            if matches!(
                name.as_str(),
                "defn"
                    | "def"
                    | "defmacro"
                    | "struct"
                    | "enum"
                    | "extern"
                    | "trait"
                    | "impl"
                    | "import"
                    | "reexport"
                    | "module"
            )
    )
}

/// True when `s` contains only whitespace and `;` line comments.
fn is_trivia_only(s: &str) -> bool {
    let mut in_comment = false;
    for c in s.chars() {
        if in_comment {
            if c == '\n' {
                in_comment = false;
            }
            continue;
        }
        match c {
            ';' => in_comment = true,
            c if c.is_whitespace() => {}
            _ => return false,
        }
    }
    true
}

/// Net open delimiter count, tracking `(`/`)` and `[`/`]` as a stack.
/// Ignores contents of string literals and `;` line comments. Returns -1 when
/// a closing delimiter is unmatched or mismatched.
fn paren_balance(s: &str) -> i32 {
    let mut stack: Vec<char> = Vec::new();
    let mut in_str = false;
    let mut escape = false;
    let mut in_comment = false;
    for c in s.chars() {
        if in_comment {
            if c == '\n' {
                in_comment = false;
            }
            continue;
        }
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
            ';' => in_comment = true,
            '"' => in_str = true,
            '(' => stack.push(')'),
            '[' => stack.push(']'),
            ')' | ']' => match stack.pop() {
                Some(expected) if expected == c => {}
                _ => return -1,
            },
            _ => {}
        }
    }
    stack.len() as i32
}

fn plain<E: std::fmt::Display>(e: E) -> String {
    format!("error: {e}\n")
}

fn render_frontend(file: &str, src: &str, e: &FrontendError) -> String {
    match e {
        FrontendError::Lex(le) => render(file, src, Loc::point(le.byte()), &le.to_string()),
        FrontendError::Parse(pe) => {
            let loc = pe.byte().map(Loc::point).unwrap_or_else(|| Loc::eof(src));
            render(file, src, loc, &pe.to_string())
        }
    }
}

fn render_typeck(map: &SourceMap, e: &typeck::TypeError) -> String {
    match e.span() {
        Some(s) => render_in_map(map, Loc::from_span(s), &e.to_string()),
        None => format!(
            "error: {e}\n  --> {}\n",
            map.entry_name().unwrap_or("<unknown>")
        ),
    }
}

fn render_macro(map: &SourceMap, e: &macroexpand::MacroError) -> String {
    match e.span() {
        Some(s) => render_in_map(map, Loc::from_span(s), &e.to_string()),
        None => format!(
            "error: {e}\n  --> {}\n",
            map.entry_name().unwrap_or("<unknown>")
        ),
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
    fn paren_balance_ignores_line_comments() {
        assert_eq!(paren_balance("; )\n(+ 1 2)"), 0);
        assert_eq!(paren_balance("(+ 1 ; )\n  2)"), 0);
        assert_eq!(paren_balance("; (\n"), 0);
        assert_eq!(paren_balance("; )\n(+ 1"), 1);
        assert_eq!(paren_balance("(\"; not a comment\") ; )"), 0);
    }

    #[test]
    fn trivia_only_input_is_skipped() {
        assert!(is_trivia_only(""));
        assert!(is_trivia_only("  \n\t"));
        assert!(is_trivia_only("; comment with )\n  ; another\n"));
        assert!(!is_trivia_only("(+ 1 2)"));
        assert!(!is_trivia_only("; comment\n(+ 1 2)"));
        assert!(!is_trivia_only("\"text\""));
    }

    #[test]
    fn definition_detection_skips_leading_comments() {
        assert!(is_definition("; leading\n\n(defn f [] -> i32 0)"));
        assert!(is_definition("  ; leading\n  (def x: i32 1)"));
        assert!(!is_definition("; comment\n(+ 1 2)"));
    }

    #[test]
    fn definition_detection_respects_token_boundaries() {
        for src in [
            "(defn f [] -> i32 0)",
            "(def x: i32 1)",
            "(def ; comment\n x: i32 1)",
            "(defmacro m [x] x)",
            "(struct S [x: i32])",
            "(enum E (A))",
            "(extern \"C\" f [] -> i32)",
            "(trait T (m [self] -> i32))",
            "(impl T for i32 (m [self] -> i32 0))",
            "(import util)",
            "(reexport util)",
            "(module foo)",
        ] {
            assert!(is_definition(src), "expected definition: {src}");
        }
        for src in [
            "(defnx)",
            "(default 1)",
            "(structx S)",
            "(enumeration)",
            "(definitely 1)",
        ] {
            assert!(!is_definition(src), "expected expression: {src}");
        }
    }

    #[test]
    fn paren_balance_tracks_delimiter_kinds() {
        assert_eq!(paren_balance("(let [x: i32 1] x)"), 0);
        assert_eq!(paren_balance("(let [x: i32 1]"), 1);
        assert_eq!(paren_balance("([)]"), -1);
        assert_eq!(paren_balance("]"), -1);
        assert_eq!(paren_balance(r#"(println "[)]")"#), 0);
    }

    #[test]
    fn expression_error_points_to_user_input() {
        let mut s = Session::new(ResolveOptions::default());
        s.eval("(defn add [x: i32] -> i32 x)").unwrap();
        let err = s.eval("(+ unknown 1)").unwrap_err();
        assert!(err.contains("<repl>:1:"), "{err}");
        assert!(err.contains("(+ unknown 1)"), "{err}");
        assert!(err.contains('^'), "{err}");
        assert!(!err.contains("repl-main"), "{err}");
    }

    #[test]
    fn definition_error_points_to_definition_input() {
        let mut s = Session::new(ResolveOptions::default());
        s.eval("(defn ok [] -> i32 1)").unwrap();
        let err = s.eval("(defn bad [] -> i32 true)").unwrap_err();
        assert!(err.contains("<repl>:1:"), "{err}");
        assert!(err.contains("(defn bad [] -> i32 true)"), "{err}");
        assert!(!err.contains("(defn ok"), "{err}");
        assert!(!err.contains("repl-main"), "{err}");
    }

    #[test]
    fn session_redefinition_replaces_definition() {
        let mut s = Session::new(ResolveOptions::default());
        assert_eq!(s.eval("(defn f [] -> i32 1)").unwrap(), "; ok");
        assert_eq!(s.eval("(defn f [] -> i32 2)").unwrap(), "; ok");
        assert_eq!(s.eval("(f)").unwrap(), "");
        let err = s.eval("(defn f [] -> i32 true)").unwrap_err();
        assert!(err.contains("<repl>:1:"), "{err}");
        // Failed redefinition leaves the previous definition intact.
        assert_eq!(s.eval("(f)").unwrap(), "");
    }

    #[test]
    fn session_const_redefinition_succeeds() {
        let mut s = Session::new(ResolveOptions::default());
        assert_eq!(s.eval("(def c: i32 1)").unwrap(), "; ok");
        assert_eq!(s.eval("(def c: i32 2)").unwrap(), "; ok");
        assert_eq!(s.eval("c").unwrap(), "");
    }

    #[test]
    fn session_defn_then_call() {
        let mut s = Session::new(ResolveOptions::default());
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
        let mut s = Session::new(ResolveOptions::default());
        assert_eq!(s.eval("(+ 10 32)").unwrap(), "");
    }

    #[test]
    fn session_unit_expression_succeeds() {
        let mut s = Session::new(ResolveOptions::default());
        // `(println "hi")` has type unit and must evaluate instead of failing
        // to typecheck inside the result-printing wrapper.
        assert_eq!(s.eval(r#"(println "hi")"#).unwrap(), "");
    }

    #[test]
    fn session_non_printable_expression_succeeds() {
        let mut s = Session::new(ResolveOptions::default());
        assert_eq!(s.eval("(vec i32)").unwrap(), "");
        assert_eq!(s.eval("(box 1)").unwrap(), "");
    }
}
