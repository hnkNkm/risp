mod ast;
mod builtins;
mod codegen;
mod diagnostic;
mod lexer;
mod macroexpand;
mod parser;
mod repl;
mod resolve;
mod sourcemap;
mod typeck;

use clap::{Parser as ClapParser, Subcommand};
use codegen::Codegen;
use diagnostic::{Loc, render, render_in_map};
use inkwell::OptimizationLevel;
use inkwell::context::Context;
use inkwell::targets::{
    CodeModel, FileType, InitializationConfig, RelocMode, Target, TargetMachine,
};
use parser::FrontendError;
use sourcemap::SourceMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(ClapParser)]
#[command(name = "risp", about = "Risp language compiler")]
struct Cli {
    /// Add a module search directory (repeatable; searched before RISP_PATH)
    #[arg(short = 'I', long = "include", value_name = "DIR", global = true)]
    include: Vec<PathBuf>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Build a .rsp file into a native executable
    Build {
        input: PathBuf,
        /// Output path (default: input stem)
        #[arg(short = 'o', long)]
        output: Option<PathBuf>,
    },
    /// Build and run
    Run { input: PathBuf },
    /// Print LLVM IR to stdout
    EmitLlvm { input: PathBuf },
    /// Print parsed AST to stdout
    EmitAst { input: PathBuf },
    /// Interactive REPL (LLVM JIT)
    Repl,
}

fn main() {
    let cli = Cli::parse();
    if let Err(e) = run(cli) {
        eprint!("{e}");
        std::process::exit(1);
    }
}

/// Run the requested command. The returned error string is already formatted
/// for terminal display (may be a multi-line diagnostic ending in `\n`).
fn run(cli: Cli) -> Result<(), String> {
    let Cli { include, cmd } = cli;
    let options = resolve::ResolveOptions {
        include_dirs: resolve::build_include_dirs(&include),
    };
    match cmd {
        Cmd::EmitAst { input } => {
            let (src, file) = load(&input)?;
            let prog = parser::parse(&src).map_err(|e| render_frontend(&file, &src, &e))?;
            println!("{prog:#?}");
        }
        Cmd::EmitLlvm { input } => {
            let (src, file) = load(&input)?;
            let mut prog = parser::parse(&src).map_err(|e| render_frontend(&file, &src, &e))?;
            let mut sources = SourceMap::with_entry(file.clone(), &src);
            resolve::resolve_with_sources(&mut prog, &input, &src, &options, &mut sources)
                .map_err(|e| resolve::render_error_map(&sources, &e))?;
            macroexpand::expand(&mut prog).map_err(|e| render_macro(&sources, &e))?;
            let mut tyck = typeck::TypeCk::new();
            tyck.check(&mut prog)
                .map_err(|e| render_typeck(&sources, &e))?;
            let context = Context::create();
            let mod_name = input.file_stem().and_then(|s| s.to_str()).unwrap_or("main");
            let mut cg = Codegen::new(&context, mod_name);
            cg.compile_program(&prog, &tyck).map_err(plain)?;
            cg.module.verify().map_err(|e| plain(e.to_string()))?;
            print!("{}", cg.module.print_to_string().to_string());
        }
        Cmd::Build { input, output } => {
            build(&input, output.as_deref(), &options)?;
        }
        Cmd::Run { input } => {
            let status = {
                let tmp = TempRunDir::new()?;
                let exe = tmp.path().join("program");
                build(&input, Some(&exe), &options)?;
                Command::new(&exe).status().map_err(plain)?
            };
            // The temporary build directory has been removed before we
            // propagate the child's exit status or report its signal.
            propagate_exit_status(status)?;
        }
        Cmd::Repl => {
            if std::env::var_os("RISP_REPL_WORKER").is_some() {
                repl::run_worker(options)?;
            } else {
                repl::run(options)?;
            }
        }
    }
    Ok(())
}

/// Temporary directory used for `risp run` executables. Removed on drop for
/// both successful and failed runs.
struct TempRunDir(PathBuf);

impl TempRunDir {
    fn new() -> Result<Self, String> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("risp-run-{}-{nanos}-{seq}", std::process::id()));
        fs::create_dir(&dir).map_err(|e| {
            plain(format!(
                "could not create temporary directory {}: {e}",
                dir.display()
            ))
        })?;
        Ok(Self(dir))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempRunDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn propagate_exit_status(status: ExitStatus) -> Result<(), String> {
    if status.success() {
        return Ok(());
    }
    if let Some(code) = status.code() {
        std::process::exit(code);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            match repl::signal_name(signal) {
                Some(name) => eprintln!("error: process killed by signal {name} ({signal})"),
                None => eprintln!("error: process killed by signal {signal}"),
            }
            std::process::exit(128 + signal);
        }
    }
    Err(plain(format!("process terminated abnormally: {status}")))
}

fn load(input: &Path) -> Result<(String, String), String> {
    let src = fs::read_to_string(input)
        .map_err(|e| plain(format!("could not read {}: {e}", input.display())))?;
    let file = input.display().to_string();
    Ok((src, file))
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

fn build(
    input: &Path,
    output: Option<&Path>,
    options: &resolve::ResolveOptions,
) -> Result<PathBuf, String> {
    let (src, file) = load(input)?;
    let mut prog = parser::parse(&src).map_err(|e| render_frontend(&file, &src, &e))?;
    let mut sources = SourceMap::with_entry(file.clone(), &src);
    resolve::resolve_with_sources(&mut prog, input, &src, options, &mut sources)
        .map_err(|e| resolve::render_error_map(&sources, &e))?;
    macroexpand::expand(&mut prog).map_err(|e| render_macro(&sources, &e))?;
    let mut tyck = typeck::TypeCk::new();
    tyck.check(&mut prog)
        .map_err(|e| render_typeck(&sources, &e))?;

    let context = Context::create();
    let mod_name = input.file_stem().and_then(|s| s.to_str()).unwrap_or("main");
    let mut cg = Codegen::new(&context, mod_name);
    cg.compile_program(&prog, &tyck).map_err(plain)?;
    cg.module.verify().map_err(|e| plain(e.to_string()))?;

    Target::initialize_native(&InitializationConfig::default()).map_err(plain)?;
    let triple = TargetMachine::get_default_triple();
    let target = Target::from_triple(&triple).map_err(|e| plain(e.to_string()))?;
    let cpu = TargetMachine::get_host_cpu_name().to_string();
    let features = TargetMachine::get_host_cpu_features().to_string();
    let tm = target
        .create_target_machine(
            &triple,
            &cpu,
            &features,
            OptimizationLevel::Default,
            RelocMode::PIC,
            CodeModel::Default,
        )
        .ok_or_else(|| plain("failed to create target machine"))?;
    cg.module.set_triple(&triple);
    cg.module
        .set_data_layout(&tm.get_target_data().get_data_layout());

    let out_path = match output {
        Some(p) => p.to_path_buf(),
        None => PathBuf::from(input.file_stem().unwrap()),
    };
    let obj_path = out_path.with_extension("o");
    tm.write_to_file(&cg.module, FileType::Object, &obj_path)
        .map_err(|e| plain(e.to_string()))?;

    let cc = std::env::var("CC").unwrap_or_else(|_| "cc".to_string());
    let runtime = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("runtime/risp_rt.c");
    let status = Command::new(&cc)
        .arg(&obj_path)
        .arg(&runtime)
        .arg("-o")
        .arg(&out_path)
        .arg("-lm")
        .status()
        .map_err(plain)?;
    if !status.success() {
        return Err(plain(format!("linker {cc} failed")));
    }
    let _ = fs::remove_file(&obj_path);
    Ok(out_path)
}
