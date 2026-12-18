//! Module resolution for `(module …)` / `(import …)` / `(reexport …)`.
//!
//! Pipeline position: parse → **resolve** → macroexpand → typeck → codegen.
//!
//! - One file = one module. Optional `(module name)` as the first top-level form;
//!   otherwise the module name is the file stem.
//! - `(import name)` loads `name.rsp` from the importer's directory, then the
//!   entry file's directory, then the configured include directories
//!   (`-I/--include` followed by `RISP_PATH`).
//! - Imported globals are prefixed with `mod/` (e.g. `add` → `math/add`) and
//!   merged into the entry program. Import cycles are rejected.
//! - `(reexport mod)`, `(reexport mod/item)`, and `(reexport mod/item as alias)`
//!   add resolve-time aliases from `current/alias` (bare in the entry/REPL) to
//!   the canonical `origmod/item`; canonical definitions are never duplicated.

use crate::ast::*;
use crate::builtins;
use crate::parser::{self, FrontendError};
use crate::sourcemap::SourceMap;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ResolveError {
    #[error("(module …) must be the first top-level form")]
    ModuleNotFirst(Span),
    #[error(
        "invalid module name {name:?}: expected a single identifier matching [A-Za-z_][A-Za-z0-9_-]*"
    )]
    InvalidModuleName { name: String, span: Span },
    #[error("module name mismatch: imported as {imported:?}, declared {declared:?}")]
    NameMismatch {
        imported: String,
        declared: String,
        span: Span,
    },
    #[error("module name `{name}` refers to two different files: {} and {}", first.display(), second.display())]
    ModuleNameCollision {
        name: String,
        first: PathBuf,
        second: PathBuf,
        span: Span,
    },
    #[error("circular import: {}", .cycle.join(" -> "))]
    Cycle { cycle: Vec<String>, span: Span },
    #[error("module `{name}` not found (searched {})", searched.join(", "))]
    NotFound {
        name: String,
        searched: Vec<String>,
        span: Span,
    },
    #[error("could not read {}: {msg}", path.display())]
    Io {
        path: PathBuf,
        msg: String,
        span: Span,
    },
    #[error(
        "invalid re-export target {target:?}: expected `mod` or `mod/item` with exactly one `/` and non-empty segments"
    )]
    InvalidReexportTarget { target: String, span: Span },
    #[error(
        "module alias re-export `(reexport {module} as {alias})` is not supported: namespaces are flat (no `{alias}/item`); re-export items individually"
    )]
    UnsupportedModuleAlias {
        module: String,
        alias: String,
        span: Span,
    },
    #[error("invalid re-export alias {name:?}: alias must be a single identifier without `/`")]
    InvalidReexportAlias { name: String, span: Span },
    #[error("re-export alias {name:?} is reserved and cannot be used as a definition")]
    ReservedReexportAlias { name: String, span: Span },
    #[error("module `{module}` has no exported item `{item}`")]
    UnknownReexportItem {
        module: String,
        item: String,
        span: Span,
    },
    #[error("re-export alias `{name}` collides with {existing}")]
    ReexportCollision {
        name: String,
        existing: &'static str,
        span: Span,
    },
    #[error("module `{name}` exports were not available for re-export")]
    ReexportUnavailable { name: String, span: Span },
    /// A resolve error whose span belongs to an imported module's source.
    #[error("{inner}")]
    InModule {
        file: String,
        src: String,
        inner: Box<ResolveError>,
    },
    /// Parse/lex error in an imported file (or, rarely, re-parse of entry).
    #[error("{err}")]
    Frontend {
        file: String,
        src: String,
        err: FrontendError,
    },
}

impl ResolveError {
    /// Span in the *entry* (or importer) file, when applicable.
    pub fn span(&self) -> Option<Span> {
        match self {
            ResolveError::ModuleNotFirst(s)
            | ResolveError::InvalidModuleName { span: s, .. }
            | ResolveError::NameMismatch { span: s, .. }
            | ResolveError::ModuleNameCollision { span: s, .. }
            | ResolveError::Cycle { span: s, .. }
            | ResolveError::NotFound { span: s, .. }
            | ResolveError::Io { span: s, .. }
            | ResolveError::InvalidReexportTarget { span: s, .. }
            | ResolveError::UnsupportedModuleAlias { span: s, .. }
            | ResolveError::InvalidReexportAlias { span: s, .. }
            | ResolveError::ReservedReexportAlias { span: s, .. }
            | ResolveError::UnknownReexportItem { span: s, .. }
            | ResolveError::ReexportCollision { span: s, .. }
            | ResolveError::ReexportUnavailable { span: s, .. } => Some(*s),
            ResolveError::InModule { .. } | ResolveError::Frontend { .. } => None,
        }
    }
}

/// Render a resolve error, unwrapping imported-module origins so the diagnostic
/// points at the actual file, line, column, and caret.
pub fn render_error(entry_file: &str, entry_src: &str, e: &ResolveError) -> String {
    use crate::diagnostic::{Loc, render};
    match e {
        ResolveError::InModule { file, src, inner } => render_error(file, src, inner),
        ResolveError::Frontend { file, src, err } => match err {
            FrontendError::Lex(le) => render(file, src, Loc::point(le.byte()), &le.to_string()),
            FrontendError::Parse(pe) => {
                let loc = pe.byte().map(Loc::point).unwrap_or_else(|| Loc::eof(src));
                render(file, src, loc, &pe.to_string())
            }
        },
        _ => match e.span() {
            Some(span) => render(entry_file, entry_src, Loc::from_span(span), &e.to_string()),
            None => format!("error: {e}\n  --> {entry_file}\n"),
        },
    }
}

/// Render a resolve error using a `SourceMap` for outer/entry spans. Errors
/// carrying their own imported-module origin (`InModule`/`Frontend`) continue
/// to render against that embedded file and source.
pub fn render_error_map(map: &SourceMap, e: &ResolveError) -> String {
    use crate::diagnostic::{Loc, render, render_in_map};
    match e {
        ResolveError::InModule { file, src, inner } => render_error(file, src, inner),
        ResolveError::Frontend { file, src, err } => match err {
            FrontendError::Lex(le) => render(file, src, Loc::point(le.byte()), &le.to_string()),
            FrontendError::Parse(pe) => {
                let loc = pe.byte().map(Loc::point).unwrap_or_else(|| Loc::eof(src));
                render(file, src, loc, &pe.to_string())
            }
        },
        _ => match e.span() {
            Some(span) => render_in_map(map, Loc::from_span(span), &e.to_string()),
            None => format!(
                "error: {e}\n  --> {}\n",
                map.entry_name().unwrap_or("<unknown>")
            ),
        },
    }
}

/// Module names must be one safe path segment (no separators, dots, or spaces).
pub fn is_valid_module_name(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn validate_module_name(name: &str, span: Span) -> Result<(), ResolveError> {
    if is_valid_module_name(name) {
        Ok(())
    } else {
        Err(ResolveError::InvalidModuleName {
            name: name.to_string(),
            span,
        })
    }
}

/// Wrap `err` with the current imported module's origin unless it is already
/// attributed to a module (or is a frontend error carrying its own file/src).
fn wrap_in_module(file: &str, src: &str, err: ResolveError) -> ResolveError {
    match err {
        ResolveError::InModule { .. } | ResolveError::Frontend { .. } => err,
        other => ResolveError::InModule {
            file: file.to_string(),
            src: src.to_string(),
            inner: Box::new(other),
        },
    }
}

/// Resolve options shared by CLI builds and the REPL.
#[derive(Debug, Default, Clone)]
pub struct ResolveOptions {
    /// Search directories after the importer and entry dirs, in order.
    /// Callers typically build this with [`build_include_dirs`], which puts
    /// CLI `-I` dirs before `RISP_PATH` entries.
    pub include_dirs: Vec<PathBuf>,
}

/// Parse a `RISP_PATH`-style value into directories, ignoring empty entries.
pub fn parse_risp_path(value: &OsStr) -> Vec<PathBuf> {
    std::env::split_paths(value)
        .filter(|p| !p.as_os_str().is_empty())
        .collect()
}

fn combine_include_dirs(cli_dirs: &[PathBuf], risp_path: Option<&OsStr>) -> Vec<PathBuf> {
    let mut dirs = cli_dirs.to_vec();
    if let Some(value) = risp_path {
        dirs.extend(parse_risp_path(value));
    }
    dirs
}

/// Build the include-directory list: CLI `-I` dirs first, then `RISP_PATH`.
pub fn build_include_dirs(cli_dirs: &[PathBuf]) -> Vec<PathBuf> {
    let risp_path = std::env::var_os("RISP_PATH");
    combine_include_dirs(cli_dirs, risp_path.as_deref())
}

/// Resolve imports and re-exports in `prog` (entry file at `entry_path` with
/// source `_entry_src`). Strips `(module …)` / `(import …)` / `(reexport …)`
/// and merges imported items (name-prefixed); re-exports become aliases.
/// Convenience wrapper that creates a `SourceMap` with the entry source.
#[allow(dead_code)] // Preserved API for tests/callers.
pub fn resolve_with_options(
    prog: &mut Program,
    entry_path: &Path,
    entry_src: &str,
    options: &ResolveOptions,
) -> Result<(), ResolveError> {
    let mut sources = SourceMap::with_entry(entry_path.display().to_string(), entry_src);
    resolve_with_sources(prog, entry_path, entry_src, options, &mut sources)
}

/// Resolve imports and re-exports in `prog`, recording each imported module's
/// source in `sources` and shifting merged module spans into virtual global
/// offsets. The caller must register the entry source at base 0 before
/// calling (see [`SourceMap::with_entry`]).
pub fn resolve_with_sources(
    prog: &mut Program,
    entry_path: &Path,
    _entry_src: &str,
    options: &ResolveOptions,
    sources: &mut SourceMap,
) -> Result<(), ResolveError> {
    let entry_dir = entry_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();
    let entry_stem = entry_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("main");

    let mut split = split_module(std::mem::take(&mut prog.items), entry_stem, true)?;

    let mut resolver = Resolver::new(
        &entry_dir,
        &split.name,
        entry_path,
        &options.include_dirs,
        sources,
    );
    let mut merged = Vec::new();
    for (imp, span) in &split.imports {
        resolver.load_module(imp, &entry_dir, *span, &mut merged)?;
    }
    let own_globals = collect_globals(&split.items);
    let base = base_exports(None, &split.items);
    resolver.apply_reexports(
        &split.reexports,
        ReexportScope::entry(&split.name),
        &entry_dir,
        &own_globals,
        base,
        &mut merged,
    )?;
    let entry_start = merged.len();
    merged.append(&mut split.items);
    apply_alias_rewrites(&resolver, &mut merged, entry_start);
    prog.items = merged;
    Ok(())
}

/// REPL: strip `(module …)` and resolve `(import …)` / `(reexport …)` from the
/// current directory plus configured include dirs. Convenience wrapper that
/// creates a `SourceMap` with an empty `<repl>` entry.
#[allow(dead_code)] // Preserved API for tests/callers.
pub fn prepare_repl(prog: &mut Program, options: &ResolveOptions) -> Result<(), ResolveError> {
    let mut sources = SourceMap::with_entry("<repl>", "");
    prepare_repl_with_sources(prog, options, &mut sources)
}

/// REPL variant that records imported module sources in `sources` and shifts
/// imported spans. The caller must register `<repl>` at base 0 with the source
/// text that was parsed.
pub fn prepare_repl_with_sources(
    prog: &mut Program,
    options: &ResolveOptions,
    sources: &mut SourceMap,
) -> Result<(), ResolveError> {
    let mut aliases = HashSet::new();
    prepare_repl_with_sources_and_aliases(prog, options, sources, &mut aliases)
}

/// Like [`prepare_repl_with_sources`], also reporting the bare top-level
/// aliases introduced by REPL re-exports (used to keep synthetic REPL wrapper
/// names collision-free).
pub fn prepare_repl_with_sources_and_aliases(
    prog: &mut Program,
    options: &ResolveOptions,
    sources: &mut SourceMap,
    aliases_out: &mut HashSet<String>,
) -> Result<(), ResolveError> {
    let entry_dir = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let entry_path = entry_dir.join("<repl>");
    let mut imports = Vec::new();
    let mut reexports = Vec::new();
    let mut kept = Vec::with_capacity(prog.items.len());
    for it in prog.items.drain(..) {
        match it {
            TopLevel::Import { name, span } => {
                validate_module_name(&name, span)?;
                imports.push((name, span));
            }
            TopLevel::Reexport {
                target,
                alias,
                span,
            } => {
                reexports.push(parse_reexport_decl(&target, alias, span)?);
            }
            TopLevel::Module { .. } => {}
            other => kept.push(other),
        }
    }

    let mut resolver = Resolver::new(
        &entry_dir,
        "<repl>",
        &entry_path,
        &options.include_dirs,
        sources,
    );
    let mut merged = Vec::new();
    for (name, span) in &imports {
        resolver.load_module(name, &entry_dir, *span, &mut merged)?;
    }
    let own_globals = collect_globals(&kept);
    let base = base_exports(None, &kept);
    resolver.apply_reexports(
        &reexports,
        ReexportScope::entry("<repl>"),
        &entry_dir,
        &own_globals,
        base,
        &mut merged,
    )?;
    let entry_start = merged.len();
    merged.append(&mut kept);
    apply_alias_rewrites(&resolver, &mut merged, entry_start);
    prog.items = merged;
    aliases_out.extend(
        resolver
            .aliases
            .keys()
            .filter(|alias| !alias.contains('/'))
            .cloned(),
    );
    Ok(())
}

struct Resolver<'a> {
    entry_dir: &'a Path,
    include_dirs: &'a [PathBuf],
    /// Source map receiving imported module sources and span bases.
    sources: &'a mut SourceMap,
    /// Canonical paths already fully loaded (deps merged).
    loaded: HashSet<PathBuf>,
    /// Active import stack as (module name, canonical path) for cycle display
    /// and canonical-path cycle detection.
    stack: Vec<(String, PathBuf)>,
    /// Module name -> canonical path seen in this compilation.
    names: HashMap<String, PathBuf>,
    /// Module name -> (exported short name -> canonical full name).
    exports: HashMap<String, BTreeMap<String, String>>,
    /// Alias full name -> canonical full name. Module aliases are qualified
    /// (`mod/alias`); entry/REPL aliases are bare.
    aliases: BTreeMap<String, String>,
}

impl<'a> Resolver<'a> {
    fn new(
        entry_dir: &'a Path,
        entry_name: &str,
        entry_path: &Path,
        include_dirs: &'a [PathBuf],
        sources: &'a mut SourceMap,
    ) -> Self {
        let entry_key = canonicalize_key(entry_path);
        let mut names = HashMap::new();
        names.insert(entry_name.to_string(), entry_key.clone());
        Self {
            entry_dir,
            include_dirs,
            sources,
            loaded: HashSet::new(),
            // Entry module on the stack so importing it again is a cycle.
            stack: vec![(entry_name.to_string(), entry_key)],
            names,
            exports: HashMap::new(),
            aliases: BTreeMap::new(),
        }
    }

    fn load_module(
        &mut self,
        name: &str,
        from_dir: &Path,
        at: Span,
        merged: &mut Vec<TopLevel>,
    ) -> Result<(), ResolveError> {
        let path = find_module(name, from_dir, self.entry_dir, self.include_dirs, at)?;
        let key = canonicalize_key(&path);

        if let Some(first) = self.names.get(name)
            && *first != key
        {
            return Err(ResolveError::ModuleNameCollision {
                name: name.to_string(),
                first: first.clone(),
                second: key,
                span: at,
            });
        }

        if self.stack.iter().any(|(_, p)| *p == key) {
            let mut cycle: Vec<String> = self.stack.iter().map(|(n, _)| n.clone()).collect();
            cycle.push(name.to_string());
            return Err(ResolveError::Cycle { cycle, span: at });
        }

        if self.loaded.contains(&key) {
            return Ok(());
        }

        let src = fs::read_to_string(&key).map_err(|e| ResolveError::Io {
            path: key.clone(),
            msg: e.to_string(),
            span: at,
        })?;
        let file = key.display().to_string();
        let parsed = parser::parse(&src).map_err(|err| ResolveError::Frontend {
            file: file.clone(),
            src: src.clone(),
            err,
        })?;
        let stem = key.file_stem().and_then(|s| s.to_str()).unwrap_or(name);
        let split =
            split_module(parsed.items, stem, true).map_err(|e| wrap_in_module(&file, &src, e))?;
        if split.name != name {
            let span = split.decl_span.unwrap_or(at);
            return Err(wrap_in_module(
                &file,
                &src,
                ResolveError::NameMismatch {
                    imported: name.to_string(),
                    declared: split.name,
                    span,
                },
            ));
        }
        if split.decl_span.is_none() {
            validate_module_name(&split.name, Span::new(0, 0))
                .map_err(|e| wrap_in_module(&file, &src, e))?;
        }
        self.names
            .entry(name.to_string())
            .or_insert_with(|| key.clone());

        self.stack.push((name.to_string(), key.clone()));
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(from_dir);
        let declared = split.name.clone();
        for (imp, span) in &split.imports {
            self.load_module(imp, parent, *span, merged)
                .map_err(|e| wrap_in_module(&file, &src, e))?;
        }
        let own_globals = collect_globals(&split.items);
        let base = base_exports(Some(&declared), &split.items);
        let exports = self
            .apply_reexports(
                &split.reexports,
                ReexportScope::module(&declared),
                parent,
                &own_globals,
                base,
                merged,
            )
            .map_err(|e| wrap_in_module(&file, &src, e))?;
        self.exports.insert(declared.clone(), exports.clone());
        let globals: HashSet<String> = exports.keys().cloned().collect();
        let mut items = prefix_items_with_globals(&declared, split.items, &globals);
        // Register the module source once (deduped by `loaded`) and move its
        // validated/prefixed items into the shared global offset space.
        let offset = self.sources.add(file, src);
        for it in &mut items {
            shift_toplevel_spans(it, offset);
        }
        merged.extend(items);
        self.loaded.insert(key);
        self.stack.pop();
        Ok(())
    }

    /// Resolve re-export forms for one module (or the entry/REPL) into aliases.
    /// `namespace_prefix` is `Some(module_name)` for imported modules and `None`
    /// for the entry/REPL, whose re-exported names are bare.
    fn apply_reexports(
        &mut self,
        reexports: &[ReexportDecl],
        scope: ReexportScope,
        from_dir: &Path,
        own_globals: &HashSet<String>,
        mut exports: BTreeMap<String, String>,
        merged: &mut Vec<TopLevel>,
    ) -> Result<BTreeMap<String, String>, ResolveError> {
        let mut reexported_names: HashSet<String> = HashSet::new();
        for decl in reexports {
            let (module, item) = match &decl.target {
                ReexportTarget::Module(module) => (module.clone(), None),
                ReexportTarget::Item { module, item } => (module.clone(), Some(item.clone())),
            };
            if let Err(err) = self.load_module(&module, from_dir, decl.span, merged) {
                // A module naming itself is a cycle even when the declared name
                // differs from the file stem and no matching `.rsp` exists.
                if module == scope.current_module && matches!(&err, ResolveError::NotFound { .. }) {
                    return Err(ResolveError::Cycle {
                        cycle: vec![scope.current_module.to_string(), module],
                        span: decl.span,
                    });
                }
                return Err(err);
            }
            let target_exports = self.exports.get(&module).cloned().ok_or_else(|| {
                ResolveError::ReexportUnavailable {
                    name: module.clone(),
                    span: decl.span,
                }
            })?;
            let candidates: Vec<(String, String)> = match &item {
                None => target_exports.into_iter().collect(),
                Some(item_name) => {
                    let canonical = target_exports.get(item_name).cloned().ok_or_else(|| {
                        ResolveError::UnknownReexportItem {
                            module: module.clone(),
                            item: item_name.clone(),
                            span: decl.span,
                        }
                    })?;
                    let alias = decl.alias.clone().unwrap_or_else(|| item_name.clone());
                    vec![(alias, canonical)]
                }
            };
            for (short, canonical) in candidates {
                validate_reexport_alias(&short, decl.span)?;
                if own_globals.contains(&short) {
                    return Err(ResolveError::ReexportCollision {
                        name: short,
                        existing: "a top-level definition in the current module",
                        span: decl.span,
                    });
                }
                if !reexported_names.insert(short.clone()) {
                    return Err(ResolveError::ReexportCollision {
                        name: short,
                        existing: "another re-export in the current module",
                        span: decl.span,
                    });
                }
                let full_alias = match scope.namespace_prefix {
                    Some(prefix) => qualify(prefix, &short),
                    None => short.clone(),
                };
                self.aliases.insert(full_alias, canonical.clone());
                exports.insert(short, canonical);
            }
        }
        Ok(exports)
    }
}

fn find_module(
    name: &str,
    from_dir: &Path,
    entry_dir: &Path,
    include_dirs: &[PathBuf],
    span: Span,
) -> Result<PathBuf, ResolveError> {
    let file_name = format!("{name}.rsp");
    let mut attempted: Vec<PathBuf> = Vec::new();
    for dir in std::iter::once(from_dir)
        .chain(std::iter::once(entry_dir))
        .chain(include_dirs.iter().map(PathBuf::as_path))
    {
        let cand = dir.join(&file_name);
        if attempted.contains(&cand) {
            continue;
        }
        if cand.is_file() {
            return Ok(cand);
        }
        attempted.push(cand);
    }
    let searched = attempted.iter().map(|p| p.display().to_string()).collect();
    Err(ResolveError::NotFound {
        name: name.to_string(),
        searched,
        span,
    })
}

fn canonicalize_key(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

#[derive(Debug, Clone)]
struct ReexportDecl {
    target: ReexportTarget,
    alias: Option<String>,
    span: Span,
}

#[derive(Debug, Clone)]
enum ReexportTarget {
    Module(String),
    Item { module: String, item: String },
}

/// Namespace context for resolving re-export aliases: imported modules use
/// qualified aliases (`name/alias`); the entry file and REPL use bare aliases.
struct ReexportScope<'a> {
    current_module: &'a str,
    namespace_prefix: Option<&'a str>,
}

impl<'a> ReexportScope<'a> {
    fn module(name: &'a str) -> Self {
        Self {
            current_module: name,
            namespace_prefix: Some(name),
        }
    }

    fn entry(current_module: &'a str) -> Self {
        Self {
            current_module,
            namespace_prefix: None,
        }
    }
}

/// Validate a `(reexport …)` form's syntax without touching the filesystem.
fn parse_reexport_decl(
    target: &str,
    alias: Option<String>,
    span: Span,
) -> Result<ReexportDecl, ResolveError> {
    let parsed = match target.matches('/').count() {
        0 => {
            validate_module_name(target, span)?;
            ReexportTarget::Module(target.to_string())
        }
        1 => {
            let (module, item) = target.split_once('/').expect("single slash");
            if item.is_empty() {
                return Err(ResolveError::InvalidReexportTarget {
                    target: target.to_string(),
                    span,
                });
            }
            validate_module_name(module, span)?;
            ReexportTarget::Item {
                module: module.to_string(),
                item: item.to_string(),
            }
        }
        _ => {
            return Err(ResolveError::InvalidReexportTarget {
                target: target.to_string(),
                span,
            });
        }
    };
    if let Some(a) = alias.as_deref() {
        validate_reexport_alias(a, span)?;
    }
    match (&parsed, &alias) {
        (ReexportTarget::Module(m), Some(a)) => Err(ResolveError::UnsupportedModuleAlias {
            module: m.clone(),
            alias: a.clone(),
            span,
        }),
        (ReexportTarget::Item { item, .. }, None) => {
            validate_reexport_alias(item, span)?;
            Ok(ReexportDecl {
                target: parsed,
                alias: None,
                span,
            })
        }
        _ => Ok(ReexportDecl {
            target: parsed,
            alias,
            span,
        }),
    }
}

fn validate_reexport_alias(alias: &str, span: Span) -> Result<(), ResolveError> {
    if alias.is_empty() || alias.contains('/') {
        return Err(ResolveError::InvalidReexportAlias {
            name: alias.to_string(),
            span,
        });
    }
    if builtins::is_reserved_name(alias) {
        return Err(ResolveError::ReservedReexportAlias {
            name: alias.to_string(),
            span,
        });
    }
    Ok(())
}

fn base_exports(prefix: Option<&str>, items: &[TopLevel]) -> BTreeMap<String, String> {
    let mut exports = BTreeMap::new();
    for name in collect_globals(items) {
        let full = match prefix {
            Some(mod_name) => qualify(mod_name, &name),
            None => name.clone(),
        };
        exports.insert(name, full);
    }
    exports
}

/// Rewrite references in module items with qualified aliases, and references in
/// entry/REPL items (`entry_start..`) with the full alias map (including bare
/// entry/REPL aliases).
fn apply_alias_rewrites(resolver: &Resolver, merged: &mut [TopLevel], entry_start: usize) {
    if resolver.aliases.is_empty() {
        return;
    }
    let qualified: BTreeMap<String, String> = resolver
        .aliases
        .iter()
        .filter(|(alias, _)| alias.contains('/'))
        .map(|(alias, canonical)| (alias.clone(), canonical.clone()))
        .collect();
    if !qualified.is_empty() {
        let mut rename = |name: &str| qualified.get(name).cloned();
        for it in &mut merged[..entry_start] {
            rewrite_toplevel(it, &mut rename, false);
        }
    }
    let mut rename = |name: &str| resolver.aliases.get(name).cloned();
    for it in &mut merged[entry_start..] {
        rewrite_toplevel(it, &mut rename, false);
    }
}

struct ModuleSplit {
    name: String,
    decl_span: Option<Span>,
    imports: Vec<(String, Span)>,
    reexports: Vec<ReexportDecl>,
    items: Vec<TopLevel>,
}

/// Split out module/import/reexport forms. If `require_module_first`,
/// `(module …)` may only appear as the first item.
fn split_module(
    raw: Vec<TopLevel>,
    file_stem: &str,
    require_module_first: bool,
) -> Result<ModuleSplit, ResolveError> {
    let mut mod_name: Option<(String, Span)> = None;
    let mut imports = Vec::new();
    let mut reexports = Vec::new();
    let mut items = Vec::new();
    let mut seen_non_module = false;

    for it in raw {
        match it {
            TopLevel::Module { name, span } => {
                if require_module_first && (seen_non_module || mod_name.is_some()) {
                    return Err(ResolveError::ModuleNotFirst(span));
                }
                if mod_name.is_some() {
                    return Err(ResolveError::ModuleNotFirst(span));
                }
                validate_module_name(&name, span)?;
                mod_name = Some((name, span));
            }
            TopLevel::Import { name, span } => {
                validate_module_name(&name, span)?;
                seen_non_module = true;
                imports.push((name, span));
            }
            TopLevel::Reexport {
                target,
                alias,
                span,
            } => {
                reexports.push(parse_reexport_decl(&target, alias, span)?);
                seen_non_module = true;
            }
            other => {
                seen_non_module = true;
                items.push(other);
            }
        }
    }

    let (name, decl_span) = match mod_name {
        Some((name, span)) => (name, Some(span)),
        None => (file_stem.to_string(), None),
    };
    Ok(ModuleSplit {
        name,
        decl_span,
        imports,
        reexports,
        items,
    })
}

#[cfg(test)]
fn prefix_items(mod_name: &str, items: Vec<TopLevel>) -> Vec<TopLevel> {
    let globals = collect_globals(&items);
    prefix_items_with_globals(mod_name, items, &globals)
}

fn prefix_items_with_globals(
    mod_name: &str,
    mut items: Vec<TopLevel>,
    globals: &HashSet<String>,
) -> Vec<TopLevel> {
    let mut rename = |name: &str| {
        if globals.contains(name) {
            Some(qualify(mod_name, name))
        } else {
            None
        }
    };
    for it in &mut items {
        rewrite_toplevel(it, &mut rename, true);
    }
    items
}

fn collect_globals(items: &[TopLevel]) -> HashSet<String> {
    let mut g = HashSet::new();
    for it in items {
        match it {
            TopLevel::Function(f) => {
                g.insert(f.name.clone());
            }
            TopLevel::GenericFunction(f) => {
                g.insert(f.name.clone());
            }
            TopLevel::Const(c) => {
                g.insert(c.name.clone());
            }
            TopLevel::Extern(e) => {
                g.insert(e.name.clone());
            }
            TopLevel::Struct(s) => {
                g.insert(s.name.clone());
            }
            TopLevel::Enum(e) => {
                g.insert(e.name.clone());
                for v in &e.variants {
                    g.insert(v.name.clone());
                }
            }
            TopLevel::Trait(t) => {
                g.insert(t.name.clone());
            }
            TopLevel::DefMacro(m) => {
                g.insert(m.name.clone());
            }
            TopLevel::Impl(_)
            | TopLevel::Module { .. }
            | TopLevel::Import { .. }
            | TopLevel::Reexport { .. } => {}
        }
    }
    g
}

fn qualify(mod_name: &str, name: &str) -> String {
    format!("{mod_name}/{name}")
}

fn rewrite_name<R: FnMut(&str) -> Option<String>>(name: &mut String, rename: &mut R) {
    if let Some(new_name) = rename(name.as_str()) {
        *name = new_name;
    }
}

/// Scope-aware identifier rewrite over one top-level item. `rename_defs`
/// controls whether definition names (function/type/macro names and enum
/// variants) are rewritten too; reference-only passes (aliases) leave canonical
/// definitions untouched.
fn rewrite_toplevel<R: FnMut(&str) -> Option<String>>(
    it: &mut TopLevel,
    rename: &mut R,
    rename_defs: bool,
) {
    match it {
        TopLevel::Function(f) => {
            if rename_defs {
                rewrite_name(&mut f.name, rename);
            }
            for p in &mut f.params {
                rewrite_type(&mut p.ty, rename);
            }
            rewrite_type(&mut f.ret, rename);
            let mut locals = HashSet::new();
            for p in &f.params {
                locals.insert(p.name.clone());
            }
            rewrite_expr(&mut f.body, rename, &mut locals, &HashSet::new());
        }
        TopLevel::GenericFunction(g) => {
            if rename_defs {
                rewrite_name(&mut g.name, rename);
            }
            for (_tp, bound) in &mut g.type_params {
                if let Some(b) = bound {
                    rewrite_name(b, rename);
                }
            }
            let type_params: HashSet<String> =
                g.type_params.iter().map(|(n, _)| n.clone()).collect();
            for p in &mut g.params {
                rewrite_type_with_params(&mut p.ty, rename, &type_params);
            }
            rewrite_type_with_params(&mut g.ret, rename, &type_params);
            let mut locals = HashSet::new();
            for p in &g.params {
                locals.insert(p.name.clone());
            }
            rewrite_expr(&mut g.body, rename, &mut locals, &type_params);
        }
        TopLevel::Const(c) => {
            if rename_defs {
                rewrite_name(&mut c.name, rename);
            }
            rewrite_type(&mut c.ty, rename);
            let mut locals = HashSet::new();
            rewrite_expr(&mut c.value, rename, &mut locals, &HashSet::new());
        }
        TopLevel::Extern(e) => {
            if rename_defs {
                rewrite_name(&mut e.name, rename);
            }
            for p in &mut e.params {
                rewrite_type(&mut p.ty, rename);
            }
            rewrite_type(&mut e.ret, rename);
        }
        TopLevel::Struct(s) => {
            if rename_defs {
                rewrite_name(&mut s.name, rename);
            }
            for f in &mut s.fields {
                rewrite_type(&mut f.ty, rename);
            }
        }
        TopLevel::Enum(e) => {
            if rename_defs {
                rewrite_name(&mut e.name, rename);
            }
            for v in &mut e.variants {
                if rename_defs {
                    rewrite_name(&mut v.name, rename);
                }
                if let Some(p) = &mut v.payload {
                    rewrite_type(p, rename);
                }
            }
        }
        TopLevel::Trait(t) => {
            if rename_defs {
                rewrite_name(&mut t.name, rename);
            }
            for m in &mut t.methods {
                for p in &mut m.params {
                    rewrite_type(&mut p.ty, rename);
                }
                rewrite_type(&mut m.ret, rename);
            }
        }
        TopLevel::Impl(ib) => {
            rewrite_name(&mut ib.trait_name, rename);
            rewrite_type(&mut ib.for_ty, rename);
            for m in &mut ib.methods {
                for p in &mut m.params {
                    rewrite_type(&mut p.ty, rename);
                }
                rewrite_type(&mut m.ret, rename);
                let mut locals = HashSet::new();
                for p in &m.params {
                    locals.insert(p.name.clone());
                }
                rewrite_expr(&mut m.body, rename, &mut locals, &HashSet::new());
            }
        }
        TopLevel::DefMacro(m) => {
            if rename_defs {
                rewrite_name(&mut m.name, rename);
            }
            // Macro params are binding names in the template; treat as locals.
            let mut locals: HashSet<String> = m.params.iter().cloned().collect();
            rewrite_expr(&mut m.template, rename, &mut locals, &HashSet::new());
        }
        TopLevel::Module { .. } | TopLevel::Import { .. } | TopLevel::Reexport { .. } => {}
    }
}

fn rewrite_type<R: FnMut(&str) -> Option<String>>(ty: &mut Type, rename: &mut R) {
    let type_params = HashSet::new();
    rewrite_type_with_params(ty, rename, &type_params);
}

fn rewrite_type_with_params<R: FnMut(&str) -> Option<String>>(
    ty: &mut Type,
    rename: &mut R,
    type_params: &HashSet<String>,
) {
    match ty {
        Type::Named(n) => {
            if !type_params.contains(n.as_str()) {
                rewrite_name(n, rename);
            }
        }
        Type::Array { elem, .. } => rewrite_type_with_params(elem, rename, type_params),
        Type::Ref(inner) => rewrite_type_with_params(inner, rename, type_params),
        Type::Box(inner) | Type::Rc(inner) | Type::Weak(inner) => {
            rewrite_type_with_params(inner, rename, type_params)
        }
        Type::Vec { elem } => rewrite_type_with_params(elem, rename, type_params),
        Type::I32 | Type::I64 | Type::F32 | Type::F64 | Type::Bool | Type::Str | Type::Unit => {}
    }
}

fn rewrite_expr<R: FnMut(&str) -> Option<String>>(
    expr: &mut Expr,
    rename: &mut R,
    locals: &mut HashSet<String>,
    type_params: &HashSet<String>,
) {
    match &mut expr.kind {
        ExprKind::Lit(_) | ExprKind::Break => {}
        ExprKind::Var(name) => {
            if !locals.contains(name.as_str()) {
                rewrite_name(name, rename);
            }
        }
        ExprKind::Set { name, value } => {
            // set! targets locals/params only; still rename the value.
            let _ = name;
            rewrite_expr(value, rename, locals, type_params);
        }
        ExprKind::SetField {
            base,
            field: _,
            value,
        } => {
            rewrite_expr(base, rename, locals, type_params);
            rewrite_expr(value, rename, locals, type_params);
        }
        ExprKind::Call { callee, args } => {
            if !locals.contains(callee.as_str()) {
                rewrite_name(callee, rename);
            }
            for a in args {
                rewrite_expr(a, rename, locals, type_params);
            }
        }
        ExprKind::If {
            cond,
            then_branch,
            else_branch,
        } => {
            rewrite_expr(cond, rename, locals, type_params);
            rewrite_expr(then_branch, rename, locals, type_params);
            rewrite_expr(else_branch, rename, locals, type_params);
        }
        ExprKind::Let { bindings, body } => {
            // Bindings are sequential in typeck/codegen/macroexpand: each
            // initializer sees outer locals plus earlier bindings in this
            // `let`, and its own name only enters scope afterwards.
            let mut inner = locals.clone();
            for b in bindings.iter_mut() {
                rewrite_type_with_params(&mut b.ty, rename, type_params);
                rewrite_expr(&mut b.value, rename, &mut inner, type_params);
                inner.insert(b.name.clone());
            }
            rewrite_expr(body, rename, &mut inner, type_params);
        }
        ExprKind::Do(es) => {
            for e in es {
                rewrite_expr(e, rename, locals, type_params);
            }
        }
        ExprKind::Cast { ty, expr } => {
            rewrite_type_with_params(ty, rename, type_params);
            rewrite_expr(expr, rename, locals, type_params);
        }
        ExprKind::While { cond, body } => {
            rewrite_expr(cond, rename, locals, type_params);
            rewrite_expr(body, rename, locals, type_params);
        }
        ExprKind::Loop { body } => rewrite_expr(body, rename, locals, type_params),
        ExprKind::ArrayLit { elem_ty, elems } => {
            rewrite_type_with_params(elem_ty, rename, type_params);
            for e in elems {
                rewrite_expr(e, rename, locals, type_params);
            }
        }
        ExprKind::BoxOf { expr } => rewrite_expr(expr, rename, locals, type_params),
        ExprKind::VecNew { elem_ty } => rewrite_type_with_params(elem_ty, rename, type_params),
        ExprKind::Field { base, field: _ } => {
            rewrite_expr(base, rename, locals, type_params);
        }
        ExprKind::Match { scrutinee, arms } => {
            rewrite_expr(scrutinee, rename, locals, type_params);
            for arm in arms {
                rewrite_name(&mut arm.variant, rename);
                let mut inner = locals.clone();
                if let Some(b) = &arm.binding {
                    inner.insert(b.clone());
                }
                rewrite_expr(&mut arm.body, rename, &mut inner, type_params);
            }
        }
    }
}

fn shift_span(span: &mut Span, offset: usize) {
    span.start = span.start.saturating_add(offset);
    span.end = span.end.saturating_add(offset);
}

fn shift_param_spans(params: &mut [Param], offset: usize) {
    for p in params {
        shift_span(&mut p.span, offset);
    }
}

fn shift_function_spans(f: &mut Function, offset: usize) {
    shift_span(&mut f.span, offset);
    shift_param_spans(&mut f.params, offset);
    shift_expr_spans(&mut f.body, offset);
}

/// Shift every source span in a top-level item by `offset` so later
/// macroexpand/typeck diagnostics can resolve imported locations through the
/// `SourceMap`. Mirrors the exhaustive traversal in `rewrite_toplevel`.
fn shift_toplevel_spans(it: &mut TopLevel, offset: usize) {
    match it {
        TopLevel::Function(f) => shift_function_spans(f, offset),
        TopLevel::GenericFunction(g) => {
            shift_span(&mut g.span, offset);
            shift_param_spans(&mut g.params, offset);
            shift_expr_spans(&mut g.body, offset);
        }
        TopLevel::Const(c) => {
            shift_span(&mut c.span, offset);
            shift_expr_spans(&mut c.value, offset);
        }
        TopLevel::Struct(s) => {
            shift_span(&mut s.span, offset);
            for f in &mut s.fields {
                shift_span(&mut f.span, offset);
            }
        }
        TopLevel::Enum(e) => {
            shift_span(&mut e.span, offset);
            for v in &mut e.variants {
                shift_span(&mut v.span, offset);
            }
        }
        TopLevel::Extern(e) => {
            shift_span(&mut e.span, offset);
            shift_param_spans(&mut e.params, offset);
        }
        TopLevel::Trait(t) => {
            shift_span(&mut t.span, offset);
            for m in &mut t.methods {
                shift_span(&mut m.span, offset);
                shift_param_spans(&mut m.params, offset);
            }
        }
        TopLevel::Impl(ib) => {
            shift_span(&mut ib.span, offset);
            for m in &mut ib.methods {
                shift_function_spans(m, offset);
            }
        }
        TopLevel::DefMacro(m) => {
            shift_span(&mut m.span, offset);
            shift_expr_spans(&mut m.template, offset);
        }
        TopLevel::Module { span, .. }
        | TopLevel::Import { span, .. }
        | TopLevel::Reexport { span, .. } => shift_span(span, offset),
    }
}

/// Shift every source span in an expression tree by `offset`.
fn shift_expr_spans(expr: &mut Expr, offset: usize) {
    shift_span(&mut expr.span, offset);
    match &mut expr.kind {
        ExprKind::Lit(_) | ExprKind::Var(_) | ExprKind::Break | ExprKind::VecNew { .. } => {}
        ExprKind::If {
            cond,
            then_branch,
            else_branch,
        } => {
            shift_expr_spans(cond, offset);
            shift_expr_spans(then_branch, offset);
            shift_expr_spans(else_branch, offset);
        }
        ExprKind::Let { bindings, body } => {
            for b in bindings {
                shift_span(&mut b.span, offset);
                shift_expr_spans(&mut b.value, offset);
            }
            shift_expr_spans(body, offset);
        }
        ExprKind::Do(exprs) => {
            for e in exprs {
                shift_expr_spans(e, offset);
            }
        }
        ExprKind::Cast { expr: inner, .. } => shift_expr_spans(inner, offset),
        ExprKind::Set { value, .. } => shift_expr_spans(value, offset),
        ExprKind::SetField { base, value, .. } => {
            shift_expr_spans(base, offset);
            shift_expr_spans(value, offset);
        }
        ExprKind::While { cond, body } => {
            shift_expr_spans(cond, offset);
            shift_expr_spans(body, offset);
        }
        ExprKind::Loop { body } => shift_expr_spans(body, offset),
        ExprKind::ArrayLit { elems, .. } => {
            for e in elems {
                shift_expr_spans(e, offset);
            }
        }
        ExprKind::BoxOf { expr: inner } => shift_expr_spans(inner, offset),
        ExprKind::Field { base: inner, .. } => shift_expr_spans(inner, offset),
        ExprKind::Match { scrutinee, arms } => {
            shift_expr_spans(scrutinee, offset);
            for arm in arms {
                shift_span(&mut arm.span, offset);
                shift_expr_spans(&mut arm.body, offset);
            }
        }
        ExprKind::Call { args, .. } => {
            for a in args {
                shift_expr_spans(a, offset);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("system clock")
                .as_nanos();
            let seq = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "risp-resolve-{}-{tag}-{nanos}-{seq}",
                std::process::id()
            ));
            fs::create_dir_all(&dir).expect("create temp dir");
            Self(dir)
        }

        fn write(&self, rel: &str, content: &str) -> PathBuf {
            let path = self.0.join(rel);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).expect("create parent dir");
            }
            fs::write(&path, content).expect("write temp file");
            path
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn resolve_src_with(path: &Path, options: &ResolveOptions) -> Result<Program, ResolveError> {
        let src = fs::read_to_string(path).expect("read entry");
        let mut prog = parser::parse(&src).expect("parse entry");
        resolve_with_options(&mut prog, path, &src, options)?;
        Ok(prog)
    }

    fn resolve_src(path: &Path) -> Result<Program, ResolveError> {
        resolve_src_with(path, &ResolveOptions::default())
    }

    fn function_names(prog: &Program) -> Vec<&str> {
        prog.items
            .iter()
            .filter_map(|it| match it {
                TopLevel::Function(f) => Some(f.name.as_str()),
                _ => None,
            })
            .collect()
    }

    fn write_marker_module(dir: &Path, marker: &str) {
        fs::create_dir_all(dir).expect("create module dir");
        fs::write(
            dir.join("util.rsp"),
            format!("(module util)\n(defn {marker} [] -> i32 1)\n"),
        )
        .expect("write module");
    }

    #[test]
    fn module_name_validation_rules() {
        for ok in ["math", "my-mod", "_x", "A1", "a_b-c"] {
            assert!(is_valid_module_name(ok), "{ok:?} should be valid");
        }
        for bad in [
            "", "a/b", "/abs", "/tmp/x", "a.b", "a b", ".", "..", "-x", "a\\b", "a:b", "é",
        ] {
            assert!(!is_valid_module_name(bad), "{bad:?} should be invalid");
        }
    }

    #[test]
    fn rejects_invalid_import_and_module_names() {
        let tmp = TempDir::new("invalid-names");
        for (file, src, bad_name) in [
            (
                "import.rsp",
                "(import a/b)\n(defn main [] -> i32 0)\n",
                "a/b",
            ),
            (
                "import_abs.rsp",
                "(import /abs)\n(defn main [] -> i32 0)\n",
                "/abs",
            ),
            (
                "module.rsp",
                "(module a/b)\n(defn main [] -> i32 0)\n",
                "a/b",
            ),
        ] {
            let entry = tmp.write(file, src);
            let err = resolve_src(&entry).unwrap_err();
            match &err {
                ResolveError::InvalidModuleName { name, .. } => assert_eq!(name, bad_name),
                other => panic!("expected InvalidModuleName, got {other:?}"),
            }
            assert!(err.span().is_some(), "invalid name should carry a span");
            assert!(err.to_string().contains("invalid module name"), "{err}");
        }
    }

    #[test]
    fn same_module_name_from_different_dirs_collides() {
        let tmp = TempDir::new("collision");
        let entry = tmp.write("entry.rsp", "(defn main [] -> i32 0)\n");
        let d1 = tmp.0.join("d1");
        let d2 = tmp.0.join("d2");
        fs::create_dir_all(&d1).unwrap();
        fs::create_dir_all(&d2).unwrap();
        let p1 = d1.join("shared.rsp");
        let p2 = d2.join("shared.rsp");
        fs::write(&p1, "(module shared)\n(defn f [] -> i32 1)\n").unwrap();
        fs::write(&p2, "(module shared)\n(defn f [] -> i32 2)\n").unwrap();

        let mut sources = SourceMap::with_entry("entry.rsp", "(defn main [] -> i32 0)\n");
        let mut resolver = Resolver::new(&tmp.0, "entry", &entry, &[], &mut sources);
        let mut merged = Vec::new();
        resolver
            .load_module("shared", &d1, Span::new(0, 1), &mut merged)
            .unwrap();
        let err = resolver
            .load_module("shared", &d2, Span::new(0, 1), &mut merged)
            .unwrap_err();
        match err {
            ResolveError::ModuleNameCollision {
                name,
                first,
                second,
                span,
            } => {
                assert_eq!(name, "shared");
                assert_eq!(first, canonicalize_key(&p1));
                assert_eq!(second, canonicalize_key(&p2));
                assert_ne!(first, second);
                assert_eq!(span, Span::new(0, 1));
            }
            other => panic!("expected ModuleNameCollision, got {other:?}"),
        }
    }

    #[test]
    fn cycle_detection_still_works_by_canonical_path() {
        let tmp = TempDir::new("cycle");
        let entry = tmp.write("main.rsp", "(import a)\n(defn main [] -> i32 0)\n");
        tmp.write("a.rsp", "(module a)\n(import b)\n(defn fa [] -> i32 1)\n");
        tmp.write("b.rsp", "(module b)\n(import a)\n(defn fb [] -> i32 2)\n");

        let err = resolve_src(&entry).unwrap_err();
        let (cycle, span) = match &err {
            ResolveError::Cycle { cycle, span } => (cycle.clone(), *span),
            ResolveError::InModule {
                file, src, inner, ..
            } => {
                assert!(file.ends_with("b.rsp"), "{file}");
                assert!(src.contains("(import a)"), "{src}");
                match inner.as_ref() {
                    ResolveError::Cycle { cycle, span } => {
                        assert_eq!(inner.span(), Some(*span));
                        (cycle.clone(), *span)
                    }
                    other => panic!("expected Cycle, got {other:?}"),
                }
            }
            other => panic!("expected Cycle, got {other:?}"),
        };
        assert_eq!(cycle, vec!["main", "a", "b", "a"]);
        assert!(
            span.end > span.start,
            "cycle span should be non-empty: {span:?}"
        );
        // The rendered error points at the offending `(import a)` in b.rsp.
        let entry_src = "(import a)\n(defn main [] -> i32 0)\n";
        let rendered = render_error("main.rsp", entry_src, &err);
        assert!(rendered.contains("b.rsp:2:1"), "{rendered}");
        assert!(rendered.contains("circular import"), "{rendered}");
        assert!(rendered.contains("(import a)"), "{rendered}");
        assert!(rendered.contains('^'), "{rendered}");
        assert!(!rendered.contains("main.rsp:"), "{rendered}");
    }

    #[test]
    fn direct_self_import_reports_entry_line_and_caret() {
        let tmp = TempDir::new("self-import");
        let entry = tmp.write("main.rsp", "(import main)\n(defn main [] -> i32 0)\n");
        let err = resolve_src(&entry).unwrap_err();
        let span = match &err {
            ResolveError::Cycle { cycle, span } => {
                assert_eq!(cycle.len(), 2);
                assert!(cycle.iter().all(|n| n == "main"), "{cycle:?}");
                *span
            }
            other => panic!("expected Cycle, got {other:?}"),
        };
        assert!(
            span.end > span.start,
            "cycle span should be non-empty: {span:?}"
        );
        assert_eq!(err.span(), Some(span));
        let entry_src = "(import main)\n(defn main [] -> i32 0)\n";
        let rendered = render_error("main.rsp", entry_src, &err);
        assert!(rendered.contains("main.rsp:1:1"), "{rendered}");
        assert!(rendered.contains("circular import"), "{rendered}");
        assert!(rendered.contains("(import main)"), "{rendered}");
        assert!(rendered.contains('^'), "{rendered}");
    }

    #[test]
    fn diamond_imports_dedup_by_canonical_path() {
        let tmp = TempDir::new("diamond");
        let entry = tmp.write(
            "main.rsp",
            "(import b)\n(import c)\n(defn main [] -> i32 0)\n",
        );
        tmp.write("b.rsp", "(module b)\n(import d)\n(defn fb [] -> i32 1)\n");
        tmp.write("c.rsp", "(module c)\n(import d)\n(defn fc [] -> i32 2)\n");
        tmp.write("d.rsp", "(module d)\n(defn fd [] -> i32 3)\n");

        let prog = resolve_src(&entry).unwrap();
        let fd_count = prog
            .items
            .iter()
            .filter(|it| matches!(it, TopLevel::Function(f) if f.name == "d/fd"))
            .count();
        assert_eq!(fd_count, 1, "diamond import should merge d once");
        let names: Vec<&str> = prog
            .items
            .iter()
            .filter_map(|it| match it {
                TopLevel::Function(f) => Some(f.name.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(names, vec!["d/fd", "b/fb", "c/fc", "main"]);
    }

    #[test]
    fn imported_resolve_errors_carry_origin_and_render_imported_source() {
        let tmp = TempDir::new("origin");
        let entry = tmp.write("main.rsp", "(import wrongmod)\n(defn main [] -> i32 0)\n");
        tmp.write("wrongmod.rsp", "(module actual)\n(defn f [] -> i32 1)\n");

        let err = resolve_src(&entry).unwrap_err();
        match &err {
            ResolveError::InModule { file, src, inner } => {
                assert!(file.ends_with("wrongmod.rsp"), "{file}");
                assert!(src.starts_with("(module actual)"));
                assert!(matches!(**inner, ResolveError::NameMismatch { .. }));
            }
            other => panic!("expected InModule, got {other:?}"),
        }
        let entry_src = "(import wrongmod)\n(defn main [] -> i32 0)\n";
        let rendered = render_error("main.rsp", entry_src, &err);
        assert!(rendered.contains("wrongmod.rsp:1:1"), "{rendered}");
        assert!(rendered.contains("module name mismatch"), "{rendered}");
        assert!(rendered.contains("(module actual)"), "{rendered}");
        assert!(rendered.contains('^'), "{rendered}");
    }

    #[test]
    fn nested_import_error_renders_nearest_module() {
        let tmp = TempDir::new("nested-origin");
        let entry = tmp.write("main.rsp", "(import a)\n(defn main [] -> i32 0)\n");
        tmp.write(
            "a.rsp",
            "(module a)\n(import missing)\n(defn fa [] -> i32 1)\n",
        );

        let err = resolve_src(&entry).unwrap_err();
        let entry_src = "(import a)\n(defn main [] -> i32 0)\n";
        let rendered = render_error("main.rsp", entry_src, &err);
        assert!(rendered.contains("a.rsp:2:1"), "{rendered}");
        assert!(rendered.contains("not found"), "{rendered}");
        assert!(rendered.contains("(import missing)"), "{rendered}");
        assert!(!rendered.contains("main.rsp:"), "{rendered}");
    }

    #[test]
    fn prefix_function_and_call() {
        let src = r#"
        (defn helper [] -> i32 1)
        (defn add [x: i32, y: i32] -> i32 (+ x (helper)))
        "#;
        let prog = parser::parse(src).unwrap();
        let items = prefix_items("math", prog.items);
        match &items[0] {
            TopLevel::Function(f) => assert_eq!(f.name, "math/helper"),
            other => panic!("{other:?}"),
        }
        match &items[1] {
            TopLevel::Function(f) => {
                assert_eq!(f.name, "math/add");
                match &f.body.kind {
                    ExprKind::Call { args, .. } => match &args[1].kind {
                        ExprKind::Call { callee, .. } => assert_eq!(callee, "math/helper"),
                        other => panic!("{other:?}"),
                    },
                    other => panic!("{other:?}"),
                }
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn prefix_set_field_rewrites_value_and_keeps_field_literal() {
        let src = r#"
        (def g: i32 1)
        (defn helper [p: Point] -> i32 (field p x))
        (defn bump [p: Point] -> i32
          (do (set-field! p x (+ (helper p) g)) (field p y)))
        "#;
        let prog = parser::parse(src).unwrap();
        let items = prefix_items("m", prog.items);
        let TopLevel::Function(f) = &items[2] else {
            panic!("expected function, got {:?}", items[2]);
        };
        assert_eq!(f.name, "m/bump");
        let ExprKind::Do(exprs) = &f.body.kind else {
            panic!("expected do, got {:?}", f.body.kind);
        };
        let ExprKind::SetField { base, field, value } = &exprs[0].kind else {
            panic!("expected set-field!, got {:?}", exprs[0].kind);
        };
        assert!(matches!(&base.kind, ExprKind::Var(name) if name == "p"));
        assert_eq!(field, "x");
        let ExprKind::Call { callee, args } = &value.kind else {
            panic!("expected + call, got {:?}", value.kind);
        };
        assert_eq!(callee, "+");
        assert!(matches!(&args[0].kind, ExprKind::Call { callee, .. } if callee == "m/helper"));
        assert!(matches!(&args[1].kind, ExprKind::Var(name) if name == "m/g"));
    }

    #[test]
    fn parse_risp_path_handles_multiple_and_ignores_empty_entries() {
        let joined = std::env::join_paths([
            Path::new("first"),
            Path::new(""),
            Path::new("second"),
            Path::new(""),
        ])
        .unwrap();
        assert_eq!(
            parse_risp_path(&joined),
            vec![PathBuf::from("first"), PathBuf::from("second")]
        );
        assert!(parse_risp_path(OsStr::new("")).is_empty());
        assert_eq!(
            parse_risp_path(OsStr::new("only")),
            vec![PathBuf::from("only")]
        );
    }

    #[test]
    fn combine_include_dirs_orders_cli_before_risp_path() {
        let env =
            std::env::join_paths([Path::new("env1"), Path::new(""), Path::new("env2")]).unwrap();
        let dirs = combine_include_dirs(&[PathBuf::from("cli")], Some(&env));
        assert_eq!(
            dirs,
            vec![
                PathBuf::from("cli"),
                PathBuf::from("env1"),
                PathBuf::from("env2")
            ]
        );
        assert_eq!(
            combine_include_dirs(&[PathBuf::from("cli")], None),
            vec![PathBuf::from("cli")]
        );
    }

    #[test]
    fn search_precedence_importer_dir_beats_entry_and_include_dirs() {
        let tmp = TempDir::new("precedence-importer");
        let entry_dir = tmp.0.join("entry");
        let importer_lib = tmp.0.join("importer_lib");
        let inc = tmp.0.join("inc");

        write_marker_module(&importer_lib, "from_importer");
        write_marker_module(&entry_dir, "from_entry");
        write_marker_module(&inc, "from_inc");
        fs::create_dir_all(&importer_lib).unwrap();
        fs::write(
            importer_lib.join("a.rsp"),
            "(module a)\n(import util)\n(defn fa [] -> i32 1)\n",
        )
        .unwrap();

        let entry = tmp.write("entry/main.rsp", "(import a)\n(defn main [] -> i32 0)\n");
        let options = ResolveOptions {
            include_dirs: vec![importer_lib, inc],
        };
        let prog = resolve_src_with(&entry, &options).unwrap();
        assert_eq!(
            function_names(&prog),
            vec!["util/from_importer", "a/fa", "main"]
        );
    }

    #[test]
    fn search_precedence_entry_dir_then_include_dir_order() {
        let tmp = TempDir::new("precedence-entry-include");
        let entry_dir = tmp.0.join("entry");
        let inc1 = tmp.0.join("inc1");
        let inc2 = tmp.0.join("inc2");

        write_marker_module(&entry_dir, "from_entry");
        write_marker_module(&inc1, "from_inc1");
        write_marker_module(&inc2, "from_inc2");
        let entry = tmp.write("entry/main.rsp", "(import util)\n(defn main [] -> i32 0)\n");

        let options = ResolveOptions {
            include_dirs: vec![inc1, inc2.clone()],
        };
        let prog = resolve_src_with(&entry, &options).unwrap();
        assert_eq!(function_names(&prog), vec!["util/from_entry", "main"]);

        fs::remove_file(entry_dir.join("util.rsp")).unwrap();
        let prog = resolve_src_with(&entry, &options).unwrap();
        assert_eq!(function_names(&prog), vec!["util/from_inc1", "main"]);

        let only_inc2 = ResolveOptions {
            include_dirs: vec![inc2],
        };
        let prog = resolve_src_with(&entry, &only_inc2).unwrap();
        assert_eq!(function_names(&prog), vec!["util/from_inc2", "main"]);
    }

    #[test]
    fn cli_include_dirs_win_over_risp_path_entries() {
        let tmp = TempDir::new("precedence-cli-env");
        let cli_dir = tmp.0.join("cli");
        let env_dir = tmp.0.join("env");
        write_marker_module(&cli_dir, "from_cli");
        write_marker_module(&env_dir, "from_env");
        let entry = tmp.write("entry/main.rsp", "(import util)\n(defn main [] -> i32 0)\n");

        let env_value = std::env::join_paths([env_dir.as_path(), Path::new("")]).unwrap();
        let include_dirs = combine_include_dirs(std::slice::from_ref(&cli_dir), Some(&env_value));
        assert_eq!(include_dirs, vec![cli_dir, env_dir]);

        let prog = resolve_src_with(&entry, &ResolveOptions { include_dirs }).unwrap();
        assert_eq!(function_names(&prog), vec!["util/from_cli", "main"]);
    }

    #[test]
    fn not_found_lists_all_attempted_candidates_in_order() {
        let tmp = TempDir::new("searched-order");
        let inc1 = tmp.0.join("inc1");
        let inc2 = tmp.0.join("inc2");
        fs::create_dir_all(&inc1).unwrap();
        fs::create_dir_all(&inc2).unwrap();
        let entry = tmp.write(
            "entry/main.rsp",
            "(import missing)\n(defn main [] -> i32 0)\n",
        );
        let options = ResolveOptions {
            include_dirs: vec![inc1.clone(), inc2.clone()],
        };
        let err = resolve_src_with(&entry, &options).unwrap_err();
        match err {
            ResolveError::NotFound { name, searched, .. } => {
                assert_eq!(name, "missing");
                let entry_dir = tmp.0.join("entry");
                assert_eq!(
                    searched,
                    vec![
                        entry_dir.join("missing.rsp").display().to_string(),
                        inc1.join("missing.rsp").display().to_string(),
                        inc2.join("missing.rsp").display().to_string(),
                    ]
                );
            }
            other => panic!("expected NotFound, got {other:?}"),
        }
    }

    #[test]
    fn nested_not_found_searched_order_starts_with_importer_dir() {
        let tmp = TempDir::new("nested-searched-order");
        let inc1 = tmp.0.join("inc1");
        let inc2 = tmp.0.join("inc2");
        fs::create_dir_all(&inc1).unwrap();
        fs::create_dir_all(&inc2).unwrap();
        fs::write(
            inc1.join("a.rsp"),
            "(module a)\n(import missing)\n(defn fa [] -> i32 1)\n",
        )
        .unwrap();
        let entry = tmp.write("entry/main.rsp", "(import a)\n(defn main [] -> i32 0)\n");
        let options = ResolveOptions {
            include_dirs: vec![inc1.clone(), inc2.clone()],
        };
        let err = resolve_src_with(&entry, &options).unwrap_err();
        let inner = match err {
            ResolveError::InModule { inner, .. } => *inner,
            other => panic!("expected InModule, got {other:?}"),
        };
        match inner {
            ResolveError::NotFound { searched, .. } => {
                let entry_dir = tmp.0.join("entry");
                assert_eq!(
                    searched,
                    vec![
                        inc1.join("missing.rsp").display().to_string(),
                        entry_dir.join("missing.rsp").display().to_string(),
                        inc2.join("missing.rsp").display().to_string(),
                    ]
                );
            }
            other => panic!("expected NotFound, got {other:?}"),
        }
    }

    #[test]
    fn prepare_repl_resolves_import_and_strips_module() {
        let tmp = TempDir::new("repl-import");
        let lib = tmp.0.join("lib");
        fs::create_dir_all(&lib).unwrap();
        fs::write(
            lib.join("replutil.rsp"),
            "(module replutil)\n(defn f [] -> i32 1)\n",
        )
        .unwrap();
        let src = "(module ignored)\n(import replutil)\n(defn main [] -> i32 0)";
        let mut prog = parser::parse(src).unwrap();
        let options = ResolveOptions {
            include_dirs: vec![lib],
        };
        prepare_repl(&mut prog, &options).unwrap();
        assert_eq!(function_names(&prog), vec!["replutil/f", "main"]);
    }

    #[test]
    fn prepare_repl_missing_import_reports_not_found() {
        let tmp = TempDir::new("repl-missing");
        let lib = tmp.0.join("lib");
        fs::create_dir_all(&lib).unwrap();
        let src = "(import repl_missing_mod)\n(defn main [] -> i32 0)";
        let mut prog = parser::parse(src).unwrap();
        let options = ResolveOptions {
            include_dirs: vec![lib.clone()],
        };
        let err = prepare_repl(&mut prog, &options).unwrap_err();
        match err {
            ResolveError::NotFound { name, searched, .. } => {
                assert_eq!(name, "repl_missing_mod");
                let cwd = std::env::current_dir().unwrap();
                assert_eq!(
                    searched,
                    vec![
                        cwd.join("repl_missing_mod.rsp").display().to_string(),
                        lib.join("repl_missing_mod.rsp").display().to_string(),
                    ]
                );
            }
            other => panic!("expected NotFound, got {other:?}"),
        }
    }

    fn find_function<'a>(prog: &'a Program, name: &str) -> &'a Function {
        prog.items
            .iter()
            .find_map(|it| match it {
                TopLevel::Function(f) if f.name == name => Some(f),
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing function {name:?}; have {:?}", function_names(prog)))
    }

    fn collect_names(expr: &Expr, callees: &mut Vec<String>, vars: &mut Vec<String>) {
        match &expr.kind {
            ExprKind::Lit(_) | ExprKind::Break => {}
            ExprKind::Var(name) => vars.push(name.clone()),
            ExprKind::Call { callee, args } => {
                callees.push(callee.clone());
                for a in args {
                    collect_names(a, callees, vars);
                }
            }
            ExprKind::If {
                cond,
                then_branch,
                else_branch,
            } => {
                collect_names(cond, callees, vars);
                collect_names(then_branch, callees, vars);
                collect_names(else_branch, callees, vars);
            }
            ExprKind::Let { bindings, body } => {
                for b in bindings {
                    collect_names(&b.value, callees, vars);
                }
                collect_names(body, callees, vars);
            }
            ExprKind::Do(es) => {
                for e in es {
                    collect_names(e, callees, vars);
                }
            }
            ExprKind::Cast { expr, .. } | ExprKind::BoxOf { expr } => {
                collect_names(expr, callees, vars);
            }
            ExprKind::Set { value, .. } => collect_names(value, callees, vars),
            ExprKind::SetField { base, value, .. } => {
                collect_names(base, callees, vars);
                collect_names(value, callees, vars);
            }
            ExprKind::While { cond, body } => {
                collect_names(cond, callees, vars);
                collect_names(body, callees, vars);
            }
            ExprKind::Loop { body } => collect_names(body, callees, vars),
            ExprKind::ArrayLit { elems, .. } => {
                for e in elems {
                    collect_names(e, callees, vars);
                }
            }
            ExprKind::VecNew { .. } => {}
            ExprKind::Field { base, .. } => collect_names(base, callees, vars),
            ExprKind::Match { scrutinee, arms } => {
                collect_names(scrutinee, callees, vars);
                for arm in arms {
                    collect_names(&arm.body, callees, vars);
                }
            }
        }
    }

    fn expr_names(expr: &Expr) -> (Vec<String>, Vec<String>) {
        let mut callees = Vec::new();
        let mut vars = Vec::new();
        collect_names(expr, &mut callees, &mut vars);
        (callees, vars)
    }

    fn function_expr_names(prog: &Program, name: &str) -> (Vec<String>, Vec<String>) {
        expr_names(&find_function(prog, name).body)
    }

    fn entry_err(tmp: &TempDir, file: &str, src: &str) -> ResolveError {
        let entry = tmp.write(file, src);
        resolve_src(&entry).unwrap_err()
    }

    #[test]
    fn reexport_item_and_alias_rewrite_references() {
        let tmp = TempDir::new("reexport-item");
        tmp.write(
            "lib.rsp",
            "(module lib)\n(defn foo [] -> i32 1)\n(defn bar [] -> i32 2)\n",
        );
        tmp.write(
            "facade.rsp",
            r#"
            (module facade)
            (import lib)
            (reexport lib/foo)
            (reexport lib/bar as renamed)
            (defn use-foo [] -> i32 (foo))
            (defn use-renamed [] -> i32 (renamed))
            "#,
        );
        let entry = tmp.write(
            "main.rsp",
            r#"
            (import facade)
            (reexport facade/foo)
            (reexport facade/renamed as entry-renamed)
            (defn main [] -> i32 (do (foo) (entry-renamed)))
            "#,
        );

        let prog = resolve_src(&entry).unwrap();
        assert_eq!(
            function_names(&prog),
            vec![
                "lib/foo",
                "lib/bar",
                "facade/use-foo",
                "facade/use-renamed",
                "main"
            ]
        );
        assert_eq!(
            function_expr_names(&prog, "facade/use-foo").0,
            vec!["lib/foo"]
        );
        assert_eq!(
            function_expr_names(&prog, "facade/use-renamed").0,
            vec!["lib/bar"]
        );
        assert_eq!(
            function_expr_names(&prog, "main").0,
            vec!["lib/foo", "lib/bar"]
        );
    }

    #[test]
    fn reexport_whole_module_covers_all_export_kinds() {
        let tmp = TempDir::new("reexport-whole");
        tmp.write(
            "lib.rsp",
            r#"
            (module lib)
            (defn add [x: i32, y: i32] -> i32 (+ x y))
            (def ANSWER: i32 40)
            (struct Point [x: i32, y: i32])
            (enum Color Red Blue)
            (trait Show (show [self] -> str))
            (defmacro twice [e] (+ e e))
            "#,
        );
        tmp.write(
            "facade.rsp",
            r#"
            (module facade)
            (reexport lib)
            (defn maker [p: Point] -> i32 (+ (add (field p x) (field p y)) ANSWER))
            (defn show-it [T: Show] [x: T] -> str (show x))
            (impl Show for Point (show [self] -> str "point"))
            (defmacro m [] (twice 7))
            (defn color [c: Color] -> i32 (match c (Red 1) (Blue 2)))
            "#,
        );
        let entry = tmp.write(
            "main.rsp",
            r#"
            (import facade)
            (reexport facade)
            (defn main [] -> i32
              (do (add 1 2) (maker (Point 1 2)) (color (Red)) (twice 3) 0))
            "#,
        );

        let prog = resolve_src(&entry).unwrap();
        assert!(
            prog.items
                .iter()
                .any(|it| matches!(it, TopLevel::Const(c) if c.name == "lib/ANSWER"))
        );
        assert!(
            prog.items
                .iter()
                .any(|it| matches!(it, TopLevel::Struct(s) if s.name == "lib/Point"))
        );
        assert!(
            prog.items
                .iter()
                .any(|it| matches!(it, TopLevel::Enum(e) if e.name == "lib/Color"))
        );
        assert!(
            prog.items
                .iter()
                .any(|it| matches!(it, TopLevel::Trait(t) if t.name == "lib/Show"))
        );

        let maker = find_function(&prog, "facade/maker");
        assert_eq!(maker.params[0].ty, Type::Named("lib/Point".into()));
        let (callees, vars) = expr_names(&maker.body);
        assert_eq!(callees, vec!["+", "lib/add"]);
        assert!(vars.contains(&"lib/ANSWER".to_string()), "{vars:?}");

        let show_it = prog
            .items
            .iter()
            .find_map(|it| match it {
                TopLevel::GenericFunction(g) if g.name == "facade/show-it" => Some(g),
                _ => None,
            })
            .expect("facade/show-it");
        assert_eq!(
            show_it.type_params,
            vec![("T".to_string(), Some("lib/Show".to_string()))]
        );

        let imp = prog
            .items
            .iter()
            .find_map(|it| match it {
                TopLevel::Impl(ib) => Some(ib),
                _ => None,
            })
            .expect("impl block");
        assert_eq!(imp.trait_name, "lib/Show");
        assert_eq!(imp.for_ty, Type::Named("lib/Point".into()));

        let defmacro = prog
            .items
            .iter()
            .find_map(|it| match it {
                TopLevel::DefMacro(m) if m.name == "facade/m" => Some(m),
                _ => None,
            })
            .expect("facade/m");
        assert_eq!(expr_names(&defmacro.template).0, vec!["lib/twice"]);

        let color = find_function(&prog, "facade/color");
        assert_eq!(color.params[0].ty, Type::Named("lib/Color".into()));
        match &color.body.kind {
            ExprKind::Match { arms, .. } => {
                let variants: Vec<&str> = arms.iter().map(|a| a.variant.as_str()).collect();
                assert_eq!(variants, vec!["lib/Red", "lib/Blue"]);
            }
            other => panic!("expected match, got {other:?}"),
        }

        assert_eq!(
            function_expr_names(&prog, "main").0,
            vec![
                "lib/add",
                "facade/maker",
                "lib/Point",
                "facade/color",
                "lib/Red",
                "lib/twice"
            ]
        );
    }

    #[test]
    fn reexport_chains_transitively_and_via_imports() {
        let tmp = TempDir::new("reexport-chain");
        tmp.write("lib.rsp", "(module lib)\n(defn foo [] -> i32 7)\n");
        tmp.write(
            "f1.rsp",
            "(module f1)\n(import lib)\n(reexport lib/foo as bar)\n",
        );
        tmp.write("f2.rsp", "(module f2)\n(reexport f1)\n");
        tmp.write(
            "client.rsp",
            "(module client)\n(import f2)\n(defn call [] -> i32 (f2/bar))\n",
        );
        let entry = tmp.write(
            "main.rsp",
            r#"
            (import client)
            (import f2)
            (reexport f2)
            (defn main [] -> i32 (do (bar) (f2/bar) (client/call)))
            "#,
        );

        let prog = resolve_src(&entry).unwrap();
        assert_eq!(
            function_names(&prog),
            vec!["lib/foo", "client/call", "main"]
        );
        assert_eq!(function_expr_names(&prog, "client/call").0, vec!["lib/foo"]);
        assert_eq!(
            function_expr_names(&prog, "main").0,
            vec!["lib/foo", "lib/foo", "client/call"]
        );
    }

    #[test]
    fn reexport_syntax_and_unknown_item_errors() {
        let tmp = TempDir::new("reexport-errors");
        tmp.write("lib.rsp", "(module lib)\n(defn foo [] -> i32 1)\n");
        let main = "(defn main [] -> i32 0)\n";

        match entry_err(&tmp, "e1.rsp", &format!("(reexport lib as x)\n{main}")) {
            ResolveError::UnsupportedModuleAlias {
                module,
                alias,
                span,
            } => {
                assert_eq!(module, "lib");
                assert_eq!(alias, "x");
                assert!(span.end > span.start);
            }
            other => panic!("expected UnsupportedModuleAlias, got {other:?}"),
        }
        // Syntax errors must win over filesystem lookup.
        match entry_err(&tmp, "e2.rsp", &format!("(reexport missing as x)\n{main}")) {
            ResolveError::UnsupportedModuleAlias { module, .. } => assert_eq!(module, "missing"),
            other => panic!("expected UnsupportedModuleAlias, got {other:?}"),
        }
        for (file, target) in [
            ("e3.rsp", "lib/foo/bar"),
            ("e4.rsp", "lib/"),
            ("e5.rsp", "missing/foo/bar"),
        ] {
            match entry_err(&tmp, file, &format!("(reexport {target})\n{main}")) {
                ResolveError::InvalidReexportTarget { span, .. } => {
                    assert!(span.end > span.start);
                }
                other => panic!("expected InvalidReexportTarget for {target}, got {other:?}"),
            }
        }
        for (file, target, bad_name) in [("e6.rsp", "/abs", ""), ("e7.rsp", "bad!/foo", "bad!")] {
            match entry_err(&tmp, file, &format!("(reexport {target})\n{main}")) {
                ResolveError::InvalidModuleName { name, .. } => assert_eq!(name, bad_name),
                other => panic!("expected InvalidModuleName for {target}, got {other:?}"),
            }
        }
        match entry_err(&tmp, "e8.rsp", &format!("(reexport lib/nope)\n{main}")) {
            ResolveError::UnknownReexportItem { module, item, span } => {
                assert_eq!(module, "lib");
                assert_eq!(item, "nope");
                assert!(span.end > span.start);
            }
            other => panic!("expected UnknownReexportItem, got {other:?}"),
        }
        match entry_err(
            &tmp,
            "e9.rsp",
            &format!("(reexport lib/foo as a/b)\n{main}"),
        ) {
            ResolveError::InvalidReexportAlias { name, .. } => assert_eq!(name, "a/b"),
            other => panic!("expected InvalidReexportAlias, got {other:?}"),
        }
        for (file, alias) in [
            ("e10.rsp", "println"),
            ("e11.rsp", "__x"),
            ("e12.rsp", "risp_x"),
            ("e13.rsp", "reexport"),
        ] {
            match entry_err(
                &tmp,
                file,
                &format!("(reexport lib/foo as {alias})\n{main}"),
            ) {
                ResolveError::ReservedReexportAlias { name, .. } => assert_eq!(name, alias),
                other => panic!("expected ReservedReexportAlias for {alias}, got {other:?}"),
            }
        }
        match entry_err(&tmp, "e14.rsp", &format!("(reexport missing)\n{main}")) {
            ResolveError::NotFound { name, .. } => assert_eq!(name, "missing"),
            other => panic!("expected NotFound, got {other:?}"),
        }
    }

    #[test]
    fn reexport_collisions_and_deterministic_expansion() {
        let tmp = TempDir::new("reexport-collisions");
        tmp.write(
            "lib.rsp",
            concat!(
                "(module lib)\n",
                "(defn zeta [] -> i32 1)\n",
                "(defn alpha [] -> i32 2)\n",
                "(defn foo [] -> i32 3)\n",
                "(defn bar [] -> i32 4)\n",
            ),
        );
        let main = "(defn main [] -> i32 0)\n";

        match entry_err(
            &tmp,
            "c1.rsp",
            &format!("(reexport lib/foo as bar)\n(defn bar [] -> i32 0)\n{main}"),
        ) {
            ResolveError::ReexportCollision { name, existing, .. } => {
                assert_eq!(name, "bar");
                assert!(existing.contains("definition"), "{existing}");
            }
            other => panic!("expected definition collision, got {other:?}"),
        }
        match entry_err(
            &tmp,
            "c2.rsp",
            &format!("(reexport lib/foo as x)\n(reexport lib/bar as x)\n{main}"),
        ) {
            ResolveError::ReexportCollision { name, existing, .. } => {
                assert_eq!(name, "x");
                assert!(existing.contains("re-export"), "{existing}");
            }
            other => panic!("expected duplicate re-export collision, got {other:?}"),
        }
        // Whole-module expansion walks exports in sorted order, so `alpha` is
        // reported before `zeta` regardless of declaration order.
        match entry_err(
            &tmp,
            "c3.rsp",
            &format!("(reexport lib)\n(defn zeta [] -> i32 0)\n(defn alpha [] -> i32 0)\n{main}"),
        ) {
            ResolveError::ReexportCollision { name, .. } => assert_eq!(name, "alpha"),
            other => panic!("expected sorted collision, got {other:?}"),
        }

        tmp.write("weird.rsp", "(module weird)\n(defn __hidden [] -> i32 1)\n");
        match entry_err(&tmp, "c4.rsp", &format!("(reexport weird)\n{main}")) {
            ResolveError::ReservedReexportAlias { name, .. } => assert_eq!(name, "__hidden"),
            other => panic!("expected reserved alias error, got {other:?}"),
        }
    }

    #[test]
    fn imported_module_reexport_errors_keep_origin() {
        let tmp = TempDir::new("reexport-origin");
        tmp.write("lib.rsp", "(module lib)\n(defn foo [] -> i32 1)\n");
        tmp.write("facade.rsp", "(module facade)\n(reexport lib/missing)\n");
        let entry = tmp.write("main.rsp", "(import facade)\n(defn main [] -> i32 0)\n");

        let err = resolve_src(&entry).unwrap_err();
        match &err {
            ResolveError::InModule { file, src, inner } => {
                assert!(file.ends_with("facade.rsp"), "{file}");
                assert!(src.starts_with("(module facade)"));
                assert!(matches!(
                    **inner,
                    ResolveError::UnknownReexportItem { ref module, ref item, .. }
                        if module == "lib" && item == "missing"
                ));
            }
            other => panic!("expected InModule, got {other:?}"),
        }
        let entry_src = "(import facade)\n(defn main [] -> i32 0)\n";
        let rendered = render_error("main.rsp", entry_src, &err);
        assert!(rendered.contains("facade.rsp:2:1"), "{rendered}");
        assert!(rendered.contains("has no exported item"), "{rendered}");
        assert!(rendered.contains("(reexport lib/missing)"), "{rendered}");
        assert!(!rendered.contains("main.rsp:"), "{rendered}");
    }

    #[test]
    fn reexport_implicit_load_and_cycle_rejection() {
        let tmp = TempDir::new("reexport-cycle");
        tmp.write("lib.rsp", "(module lib)\n(defn foo [] -> i32 1)\n");
        let entry = tmp.write(
            "implicit.rsp",
            "(reexport lib)\n(defn main [] -> i32 (foo))\n",
        );
        let prog = resolve_src(&entry).unwrap();
        assert_eq!(function_names(&prog), vec!["lib/foo", "main"]);
        assert_eq!(function_expr_names(&prog, "main").0, vec!["lib/foo"]);

        tmp.write("a.rsp", "(module a)\n(reexport a)\n(defn fa [] -> i32 1)\n");
        let entry = tmp.write("cycle.rsp", "(import a)\n(defn main [] -> i32 0)\n");
        let err = resolve_src(&entry).unwrap_err();
        match &err {
            ResolveError::InModule { file, inner, .. } => {
                assert!(file.ends_with("a.rsp"), "{file}");
                match inner.as_ref() {
                    ResolveError::Cycle { cycle, span } => {
                        assert_eq!(cycle.first().map(String::as_str), Some("cycle"));
                        assert_eq!(cycle.last().map(String::as_str), Some("a"));
                        assert!(
                            span.end > span.start,
                            "cycle span should be non-empty: {span:?}"
                        );
                    }
                    other => panic!("expected Cycle, got {other:?}"),
                }
            }
            other => panic!("expected InModule, got {other:?}"),
        }

        // A declared module name differing from the file stem still detects
        // self re-export as a cycle without requiring `<declared>.rsp`.
        let entry = tmp.write(
            "declared.rsp",
            "(module custom)\n(reexport custom)\n(defn main [] -> i32 0)\n",
        );
        match resolve_src(&entry).unwrap_err() {
            ResolveError::Cycle { cycle, span } => {
                assert_eq!(cycle, vec!["custom", "custom"]);
                assert!(
                    span.end > span.start,
                    "cycle span should be non-empty: {span:?}"
                );
            }
            other => panic!("expected Cycle, got {other:?}"),
        }
    }

    #[test]
    fn reexport_aliases_are_scope_aware() {
        let tmp = TempDir::new("reexport-scope");
        tmp.write(
            "lib.rsp",
            "(module lib)\n(defn foo [] -> i32 1)\n(struct Point [x: i32])\n",
        );
        let entry = tmp.write(
            "main.rsp",
            r#"
            (reexport lib/foo as bar)
            (reexport lib/Point as T)
            (defn param-shadow [bar: i32] -> i32 bar)
            (defn let-shadow [] -> i32 (let [bar: i32 5] bar))
            (defn free-call [] -> i32 (bar))
            (defmacro mac [bar] (bar))
            (defn generic-id [T] [x: T] -> T x)
            (defn mk [] -> T (T 1))
            (defn uses-fn [] -> i32
              (do (param-shadow (bar)) (let-shadow) (free-call)))
            "#,
        );

        let prog = resolve_src(&entry).unwrap();
        assert_eq!(
            expr_names(&find_function(&prog, "param-shadow").body).1,
            vec!["bar"]
        );
        assert_eq!(
            expr_names(&find_function(&prog, "let-shadow").body).1,
            vec!["bar"]
        );
        assert_eq!(function_expr_names(&prog, "free-call").0, vec!["lib/foo"]);
        let defmacro = prog
            .items
            .iter()
            .find_map(|it| match it {
                TopLevel::DefMacro(m) if m.name == "mac" => Some(m),
                _ => None,
            })
            .expect("mac");
        assert_eq!(expr_names(&defmacro.template).0, vec!["bar"]);
        assert!(expr_names(&defmacro.template).1.is_empty());

        let generic_id = prog
            .items
            .iter()
            .find_map(|it| match it {
                TopLevel::GenericFunction(g) if g.name == "generic-id" => Some(g),
                _ => None,
            })
            .expect("generic-id");
        assert_eq!(generic_id.params[0].ty, Type::Named("T".into()));
        assert_eq!(generic_id.ret, Type::Named("T".into()));

        let mk = find_function(&prog, "mk");
        assert_eq!(mk.ret, Type::Named("lib/Point".into()));
        assert_eq!(function_expr_names(&prog, "mk").0, vec!["lib/Point"]);

        assert_eq!(
            function_expr_names(&prog, "uses-fn").0,
            vec!["param-shadow", "lib/foo", "let-shadow", "free-call"]
        );
    }

    #[test]
    fn sequential_let_bindings_are_scope_aware_for_aliases_and_globals() {
        let tmp = TempDir::new("sequential-let");
        tmp.write(
            "lib.rsp",
            r#"
            (module lib)
            (def bar: i32 100)
            (defn shadow [] -> i32
              (let [bar: i32 1, y: i32 bar] (+ y bar)))
            (defn use-global [] -> i32
              (let [y: i32 bar] y))
            "#,
        );
        let entry = tmp.write(
            "main.rsp",
            r#"
            (reexport lib/bar as bar)
            (reexport lib/shadow as shadow)
            (reexport lib/use-global as use-global)
            (defmacro mac [] (let [bar: i32 1, y: i32 bar] (+ y bar)))
            (defn shadowed [] -> i32
              (let [bar: i32 1, y: i32 bar]
                (+ y bar)))
            (defn repeated [] -> i32
              (let [bar: i32 1, bar: i32 (+ bar 1)] bar))
            (defn nested [] -> i32
              (let [bar: i32 1]
                (let [bar: i32 (+ bar 1), y: i32 bar]
                  (+ y bar))))
            (defn global-use [] -> i32
              (let [y: i32 bar]
                (+ y (shadow))))
            "#,
        );

        let prog = resolve_src(&entry).unwrap();
        // Imported module global shadowed by an earlier binding in the same let.
        assert_eq!(
            expr_names(&find_function(&prog, "lib/shadow").body).1,
            vec!["bar", "y", "bar"]
        );
        // A let initializer before its own binding still sees the imported global.
        assert_eq!(
            expr_names(&find_function(&prog, "lib/use-global").body).1,
            vec!["lib/bar", "y"]
        );
        // Re-export alias shadowed by an earlier binding.
        assert_eq!(
            expr_names(&find_function(&prog, "shadowed").body).1,
            vec!["bar", "y", "bar"]
        );
        // Repeated same-name bindings: the second initializer sees the first.
        assert_eq!(
            expr_names(&find_function(&prog, "repeated").body).1,
            vec!["bar", "bar"]
        );
        // Nested lets: inner initializer sees outer binding, then shadows it.
        assert_eq!(
            expr_names(&find_function(&prog, "nested").body).1,
            vec!["bar", "bar", "y", "bar"]
        );
        // Alias still rewrites outside shadowing and in callee position.
        let (callees, vars) = expr_names(&find_function(&prog, "global-use").body);
        assert_eq!(callees, vec!["+", "lib/shadow"]);
        assert_eq!(vars, vec!["lib/bar", "y"]);
        // Macro templates follow the same sequential let scope rules.
        let defmacro = prog
            .items
            .iter()
            .find_map(|it| match it {
                TopLevel::DefMacro(m) if m.name == "mac" => Some(m),
                _ => None,
            })
            .expect("mac");
        assert_eq!(expr_names(&defmacro.template).1, vec!["bar", "y", "bar"]);
    }

    #[test]
    fn prepare_repl_reexport_applies_bare_aliases() {
        let tmp = TempDir::new("repl-reexport");
        let lib = tmp.0.join("lib");
        fs::create_dir_all(&lib).unwrap();
        fs::write(
            lib.join("repllib.rsp"),
            "(module repllib)\n(defn f [] -> i32 1)\n(defn g [] -> i32 2)\n",
        )
        .unwrap();
        let src = "(import repllib)\n(reexport repllib/f as h)\n(reexport repllib/g)\n(defn main [] -> i32 (+ (h) (g)))";
        let mut prog = parser::parse(src).unwrap();
        let options = ResolveOptions {
            include_dirs: vec![lib],
        };
        prepare_repl(&mut prog, &options).unwrap();
        assert_eq!(
            function_names(&prog),
            vec!["repllib/f", "repllib/g", "main"]
        );
        assert_eq!(
            function_expr_names(&prog, "main").0,
            vec!["+", "repllib/f", "repllib/g"]
        );
    }

    #[test]
    fn imported_module_spans_shift_into_source_map() {
        let tmp = TempDir::new("span-shift");
        let entry_src = "(import m)\n(defn main [] -> i32 0)\n";
        let entry = tmp.write("main.rsp", entry_src);
        let mod_src = "(module m)\n(defn add [x: i32, y: i32] -> i32 (+ x y))\n";
        tmp.write("m.rsp", mod_src);

        let mut map = SourceMap::with_entry("main.rsp", entry_src);
        let mut prog = parser::parse(entry_src).unwrap();
        resolve_with_sources(
            &mut prog,
            &entry,
            entry_src,
            &ResolveOptions::default(),
            &mut map,
        )
        .unwrap();

        // Entry items stay at base 0 with their original spans.
        let raw_entry = parser::parse(entry_src).unwrap();
        let raw_main = raw_entry
            .items
            .iter()
            .find_map(|it| match it {
                TopLevel::Function(f) if f.name == "main" => Some(f),
                _ => None,
            })
            .unwrap();
        let entry_main = find_function(&prog, "main");
        assert_eq!(entry_main.span, raw_main.span);
        assert_eq!(
            map.locate(entry_main.body.span.start),
            Some(("main.rsp", entry_src, entry_main.body.span.start))
        );

        // Every imported AST span (item, params, body, nested args) maps back
        // to the module source at the original local offset.
        let add = find_function(&prog, "m/add");
        let (name, src, local) = map.locate(add.span.start).unwrap();
        assert!(name.ends_with("m.rsp"), "{name}");
        assert_eq!(src, mod_src);
        assert_eq!(local, mod_src.find("(defn add").unwrap());

        let (_, _, local_param) = map.locate(add.params[0].span.start).unwrap();
        assert_eq!(&src[local_param..local_param + 1], "x");
        let (_, _, local_body) = map.locate(add.body.span.start).unwrap();
        assert!(src[local_body..].starts_with("(+ x y)"));
        match &add.body.kind {
            ExprKind::Call { args, .. } => {
                let (_, _, local_arg) = map.locate(args[0].span.start).unwrap();
                assert_eq!(&src[local_arg..local_arg + 1], "x");
            }
            other => panic!("expected call, got {other:?}"),
        }
    }

    #[test]
    fn nested_import_spans_use_their_own_module_sources() {
        let tmp = TempDir::new("nested-shift");
        let entry_src = "(import a)\n(defn main [] -> i32 0)\n";
        let entry = tmp.write("main.rsp", entry_src);
        let a_src = "(module a)\n(import b)\n(defn fa [] -> i32 (b/fb))\n";
        let b_src = "(module b)\n(defn fb [] -> i32 42)\n";
        tmp.write("a.rsp", a_src);
        tmp.write("b.rsp", b_src);

        let mut map = SourceMap::with_entry("main.rsp", entry_src);
        let mut prog = parser::parse(entry_src).unwrap();
        resolve_with_sources(
            &mut prog,
            &entry,
            entry_src,
            &ResolveOptions::default(),
            &mut map,
        )
        .unwrap();

        let fa = find_function(&prog, "a/fa");
        let (name, src, local) = map.locate(fa.span.start).unwrap();
        assert!(name.ends_with("a.rsp"), "{name}");
        assert_eq!(src, a_src);
        assert!(src[local..].starts_with("(defn fa"));

        let fb = find_function(&prog, "b/fb");
        let (name, src, local) = map.locate(fb.span.start).unwrap();
        assert!(name.ends_with("b.rsp"), "{name}");
        assert_eq!(src, b_src);
        assert!(src[local..].starts_with("(defn fb"));
    }

    #[test]
    fn render_error_map_renders_entry_span_and_keeps_in_module_origin() {
        let tmp = TempDir::new("render-map");
        let entry_src = "(import wrongmod)\n(defn main [] -> i32 0)\n";
        let entry = tmp.write("main.rsp", entry_src);
        tmp.write("wrongmod.rsp", "(module actual)\n(defn f [] -> i32 1)\n");
        let mut map = SourceMap::with_entry("main.rsp", entry_src);
        let mut prog = parser::parse(entry_src).unwrap();
        let err = resolve_with_sources(
            &mut prog,
            &entry,
            entry_src,
            &ResolveOptions::default(),
            &mut map,
        )
        .unwrap_err();
        let rendered = render_error_map(&map, &err);
        assert!(rendered.contains("wrongmod.rsp:1:1"), "{rendered}");
        assert!(rendered.contains("(module actual)"), "{rendered}");
        assert!(!rendered.contains("main.rsp:"), "{rendered}");

        // Entry-file resolve span still renders against the entry name/source.
        let entry_err =
            resolve_src(&tmp.write("bad_entry.rsp", "(import a/b)\n(defn main [] -> i32 0)\n"))
                .unwrap_err();
        let bad_src = "(import a/b)\n(defn main [] -> i32 0)\n";
        let bad_map = SourceMap::with_entry("bad_entry.rsp", bad_src);
        let rendered = render_error_map(&bad_map, &entry_err);
        assert!(rendered.contains("bad_entry.rsp:1:1"), "{rendered}");
        assert!(rendered.contains("(import a/b)"), "{rendered}");
    }
}
