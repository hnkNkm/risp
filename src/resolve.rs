//! Module resolution for `(module …)` / `(import …)`.
//!
//! Pipeline position: parse → **resolve** → macroexpand → typeck → codegen.
//!
//! - One file = one module. Optional `(module name)` as the first top-level form;
//!   otherwise the module name is the file stem.
//! - `(import name)` loads `name.rsp` from the importer's directory, then the
//!   entry file's directory.
//! - Imported globals are prefixed with `mod/` (e.g. `add` → `math/add`) and
//!   merged into the entry program. Import cycles are rejected.

use crate::ast::*;
use crate::parser::{self, FrontendError};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ResolveError {
    #[error("import not supported in REPL")]
    ImportInRepl,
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
    #[error("circular import: {}", .0.join(" -> "))]
    Cycle(Vec<String>),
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
            | ResolveError::NotFound { span: s, .. }
            | ResolveError::Io { span: s, .. } => Some(*s),
            ResolveError::ImportInRepl
            | ResolveError::Cycle(_)
            | ResolveError::InModule { .. }
            | ResolveError::Frontend { .. } => None,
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

/// Resolve imports in `prog` (entry file at `entry_path` with source `_entry_src`).
/// Strips `(module …)` / `(import …)` and merges imported items (name-prefixed).
pub fn resolve(
    prog: &mut Program,
    entry_path: &Path,
    _entry_src: &str,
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

    let mut resolver = Resolver::new(&entry_dir, &split.name, entry_path);
    let mut merged = Vec::new();
    for (imp, span) in &split.imports {
        resolver.load_module(imp, &entry_dir, *span, &mut merged)?;
    }

    merged.append(&mut split.items);
    prog.items = merged;
    Ok(())
}

/// REPL: reject `(import …)`; strip `(module …)`.
pub fn prepare_repl(prog: &mut Program) -> Result<(), ResolveError> {
    let mut kept = Vec::with_capacity(prog.items.len());
    for it in prog.items.drain(..) {
        match it {
            TopLevel::Import { .. } => return Err(ResolveError::ImportInRepl),
            TopLevel::Module { .. } => {}
            other => kept.push(other),
        }
    }
    prog.items = kept;
    Ok(())
}

struct Resolver<'a> {
    entry_dir: &'a Path,
    /// Canonical paths already fully loaded (deps merged).
    loaded: HashSet<PathBuf>,
    /// Active import stack as (module name, canonical path) for cycle display
    /// and canonical-path cycle detection.
    stack: Vec<(String, PathBuf)>,
    /// Module name -> canonical path seen in this compilation.
    names: HashMap<String, PathBuf>,
}

impl<'a> Resolver<'a> {
    fn new(entry_dir: &'a Path, entry_name: &str, entry_path: &Path) -> Self {
        let entry_key = canonicalize_key(entry_path);
        let mut names = HashMap::new();
        names.insert(entry_name.to_string(), entry_key.clone());
        Self {
            entry_dir,
            loaded: HashSet::new(),
            // Entry module on the stack so importing it again is a cycle.
            stack: vec![(entry_name.to_string(), entry_key)],
            names,
        }
    }

    fn load_module(
        &mut self,
        name: &str,
        from_dir: &Path,
        at: Span,
        merged: &mut Vec<TopLevel>,
    ) -> Result<(), ResolveError> {
        let path = find_module(name, from_dir, self.entry_dir, at)?;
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
            return Err(ResolveError::Cycle(cycle));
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
        let parent = key
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(from_dir);
        let declared = split.name.clone();
        for (imp, span) in &split.imports {
            self.load_module(imp, parent, *span, merged)
                .map_err(|e| wrap_in_module(&file, &src, e))?;
        }
        merged.extend(prefix_items(&declared, split.items));
        self.loaded.insert(key);
        self.stack.pop();
        Ok(())
    }
}

fn find_module(
    name: &str,
    from_dir: &Path,
    entry_dir: &Path,
    span: Span,
) -> Result<PathBuf, ResolveError> {
    let mut searched = Vec::new();
    for dir in [from_dir, entry_dir] {
        let cand = dir.join(format!("{name}.rsp"));
        searched.push(cand.display().to_string());
        if cand.is_file() {
            return Ok(cand);
        }
    }
    Err(ResolveError::NotFound {
        name: name.to_string(),
        searched,
        span,
    })
}

fn canonicalize_key(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

struct ModuleSplit {
    name: String,
    decl_span: Option<Span>,
    imports: Vec<(String, Span)>,
    items: Vec<TopLevel>,
}

/// Split out module/import forms. If `require_module_first`, `(module …)` may
/// only appear as the first item.
fn split_module(
    raw: Vec<TopLevel>,
    file_stem: &str,
    require_module_first: bool,
) -> Result<ModuleSplit, ResolveError> {
    let mut mod_name: Option<(String, Span)> = None;
    let mut imports = Vec::new();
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
        items,
    })
}

fn prefix_items(mod_name: &str, mut items: Vec<TopLevel>) -> Vec<TopLevel> {
    let globals = collect_globals(&items);
    for it in &mut items {
        prefix_toplevel(it, mod_name, &globals);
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
            TopLevel::Impl(_) | TopLevel::Module { .. } | TopLevel::Import { .. } => {}
        }
    }
    g
}

fn qualify(mod_name: &str, name: &str) -> String {
    format!("{mod_name}/{name}")
}

fn rename_if_global(name: &mut String, mod_name: &str, globals: &HashSet<String>) {
    if globals.contains(name.as_str()) {
        *name = qualify(mod_name, name);
    }
}

fn prefix_toplevel(it: &mut TopLevel, mod_name: &str, globals: &HashSet<String>) {
    match it {
        TopLevel::Function(f) => {
            rename_if_global(&mut f.name, mod_name, globals);
            for p in &mut f.params {
                rename_type(&mut p.ty, mod_name, globals);
            }
            rename_type(&mut f.ret, mod_name, globals);
            let mut locals = HashSet::new();
            for p in &f.params {
                locals.insert(p.name.clone());
            }
            rename_expr(&mut f.body, mod_name, globals, &mut locals);
        }
        TopLevel::GenericFunction(g) => {
            rename_if_global(&mut g.name, mod_name, globals);
            for (_tp, bound) in &mut g.type_params {
                if let Some(b) = bound {
                    rename_if_global(b, mod_name, globals);
                }
            }
            let mut type_params: HashSet<String> =
                g.type_params.iter().map(|(n, _)| n.clone()).collect();
            for p in &mut g.params {
                rename_type_with_params(&mut p.ty, mod_name, globals, &type_params);
            }
            rename_type_with_params(&mut g.ret, mod_name, globals, &type_params);
            let mut locals = HashSet::new();
            for p in &g.params {
                locals.insert(p.name.clone());
            }
            // Type params are not value locals; keep them out of value rename.
            let _ = &mut type_params;
            rename_expr(&mut g.body, mod_name, globals, &mut locals);
        }
        TopLevel::Const(c) => {
            rename_if_global(&mut c.name, mod_name, globals);
            rename_type(&mut c.ty, mod_name, globals);
            let mut locals = HashSet::new();
            rename_expr(&mut c.value, mod_name, globals, &mut locals);
        }
        TopLevel::Extern(e) => {
            rename_if_global(&mut e.name, mod_name, globals);
            for p in &mut e.params {
                rename_type(&mut p.ty, mod_name, globals);
            }
            rename_type(&mut e.ret, mod_name, globals);
        }
        TopLevel::Struct(s) => {
            rename_if_global(&mut s.name, mod_name, globals);
            for f in &mut s.fields {
                rename_type(&mut f.ty, mod_name, globals);
            }
        }
        TopLevel::Enum(e) => {
            rename_if_global(&mut e.name, mod_name, globals);
            for v in &mut e.variants {
                rename_if_global(&mut v.name, mod_name, globals);
                if let Some(p) = &mut v.payload {
                    rename_type(p, mod_name, globals);
                }
            }
        }
        TopLevel::Trait(t) => {
            rename_if_global(&mut t.name, mod_name, globals);
            for m in &mut t.methods {
                for p in &mut m.params {
                    rename_type(&mut p.ty, mod_name, globals);
                }
                rename_type(&mut m.ret, mod_name, globals);
            }
        }
        TopLevel::Impl(ib) => {
            rename_if_global(&mut ib.trait_name, mod_name, globals);
            rename_type(&mut ib.for_ty, mod_name, globals);
            for m in &mut ib.methods {
                for p in &mut m.params {
                    rename_type(&mut p.ty, mod_name, globals);
                }
                rename_type(&mut m.ret, mod_name, globals);
                let mut locals = HashSet::new();
                for p in &m.params {
                    locals.insert(p.name.clone());
                }
                rename_expr(&mut m.body, mod_name, globals, &mut locals);
            }
        }
        TopLevel::DefMacro(m) => {
            rename_if_global(&mut m.name, mod_name, globals);
            // Macro params are binding names in the template; treat as locals.
            let mut locals: HashSet<String> = m.params.iter().cloned().collect();
            rename_expr(&mut m.template, mod_name, globals, &mut locals);
        }
        TopLevel::Module { .. } | TopLevel::Import { .. } => {}
    }
}

fn rename_type(ty: &mut Type, mod_name: &str, globals: &HashSet<String>) {
    rename_type_with_params(ty, mod_name, globals, &HashSet::new())
}

fn rename_type_with_params(
    ty: &mut Type,
    mod_name: &str,
    globals: &HashSet<String>,
    type_params: &HashSet<String>,
) {
    match ty {
        Type::Named(n) => {
            if !type_params.contains(n.as_str()) {
                rename_if_global(n, mod_name, globals);
            }
        }
        Type::Array { elem, .. } => rename_type_with_params(elem, mod_name, globals, type_params),
        Type::Ref(inner) => rename_type_with_params(inner, mod_name, globals, type_params),
        Type::Box(inner) | Type::Rc(inner) | Type::Weak(inner) => {
            rename_type_with_params(inner, mod_name, globals, type_params)
        }
        Type::Vec { elem } => rename_type_with_params(elem, mod_name, globals, type_params),
        Type::I32 | Type::I64 | Type::F32 | Type::F64 | Type::Bool | Type::Str | Type::Unit => {}
    }
}

fn rename_expr(
    expr: &mut Expr,
    mod_name: &str,
    globals: &HashSet<String>,
    locals: &mut HashSet<String>,
) {
    match &mut expr.kind {
        ExprKind::Lit(_) | ExprKind::Break => {}
        ExprKind::Var(name) => {
            if !locals.contains(name.as_str()) {
                rename_if_global(name, mod_name, globals);
            }
        }
        ExprKind::Set { name, value } => {
            // set! targets locals/params only; still rename the value.
            let _ = name;
            rename_expr(value, mod_name, globals, locals);
        }
        ExprKind::Call { callee, args } => {
            if !locals.contains(callee.as_str()) {
                rename_if_global(callee, mod_name, globals);
            }
            for a in args {
                rename_expr(a, mod_name, globals, locals);
            }
        }
        ExprKind::If {
            cond,
            then_branch,
            else_branch,
        } => {
            rename_expr(cond, mod_name, globals, locals);
            rename_expr(then_branch, mod_name, globals, locals);
            rename_expr(else_branch, mod_name, globals, locals);
        }
        ExprKind::Let { bindings, body } => {
            for b in bindings.iter_mut() {
                rename_type(&mut b.ty, mod_name, globals);
                rename_expr(&mut b.value, mod_name, globals, locals);
            }
            let mut inner = locals.clone();
            for b in bindings.iter() {
                inner.insert(b.name.clone());
            }
            rename_expr(body, mod_name, globals, &mut inner);
        }
        ExprKind::Do(es) => {
            for e in es {
                rename_expr(e, mod_name, globals, locals);
            }
        }
        ExprKind::Cast { ty, expr } => {
            rename_type(ty, mod_name, globals);
            rename_expr(expr, mod_name, globals, locals);
        }
        ExprKind::While { cond, body } => {
            rename_expr(cond, mod_name, globals, locals);
            rename_expr(body, mod_name, globals, locals);
        }
        ExprKind::Loop { body } => rename_expr(body, mod_name, globals, locals),
        ExprKind::ArrayLit { elem_ty, elems } => {
            rename_type(elem_ty, mod_name, globals);
            for e in elems {
                rename_expr(e, mod_name, globals, locals);
            }
        }
        ExprKind::BoxOf { expr } => rename_expr(expr, mod_name, globals, locals),
        ExprKind::VecNew { elem_ty } => rename_type(elem_ty, mod_name, globals),
        ExprKind::Field { base, field: _ } => {
            rename_expr(base, mod_name, globals, locals);
        }
        ExprKind::Match { scrutinee, arms } => {
            rename_expr(scrutinee, mod_name, globals, locals);
            for arm in arms {
                rename_if_global(&mut arm.variant, mod_name, globals);
                let mut inner = locals.clone();
                if let Some(b) = &arm.binding {
                    inner.insert(b.clone());
                }
                rename_expr(&mut arm.body, mod_name, globals, &mut inner);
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

    fn resolve_src(path: &Path) -> Result<Program, ResolveError> {
        let src = fs::read_to_string(path).expect("read entry");
        let mut prog = parser::parse(&src).expect("parse entry");
        resolve(&mut prog, path, &src)?;
        Ok(prog)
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

        let mut resolver = Resolver::new(&tmp.0, "entry", &entry);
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
        let cycle = match err {
            ResolveError::Cycle(names) => names,
            ResolveError::InModule { file, inner, .. } => {
                assert!(file.ends_with("b.rsp"), "{file}");
                match *inner {
                    ResolveError::Cycle(names) => names,
                    other => panic!("expected Cycle, got {other:?}"),
                }
            }
            other => panic!("expected Cycle, got {other:?}"),
        };
        assert_eq!(cycle, vec!["main", "a", "b", "a"]);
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
    fn prepare_repl_rejects_import() {
        let src = "(import math)\n(defn main [] -> i32 0)";
        let mut prog = parser::parse(src).unwrap();
        let err = prepare_repl(&mut prog).unwrap_err();
        assert!(matches!(err, ResolveError::ImportInRepl));
    }
}
