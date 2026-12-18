//! Syntactic macro expansion (`defmacro`).
//!
//! Collects `TopLevel::DefMacro` items, strips them from the program, then
//! expands `Call` forms whose callee is a macro name. Arguments are expanded
//! before substitution, and template-introduced `let` / `match` binders are
//! renamed (gensymmed) so they cannot capture call-site identifiers.

use crate::ast::*;
use crate::builtins;
use std::collections::{HashMap, HashSet};
use thiserror::Error;

const MAX_EXPAND_DEPTH: u32 = 64;

#[derive(Debug, Error)]
pub enum MacroError {
    #[error("duplicate macro definition {0:?}")]
    Duplicate(String, Span),
    #[error("duplicate macro parameter {0:?}")]
    DuplicateParam(String, Span),
    #[error("invalid macro name {0:?}: collides with special form or top-level definition")]
    InvalidName(String, Span),
    #[error("macro name {0:?} collides with builtin")]
    BuiltinShadow(String, Span),
    #[error("macro set! target must be a variable")]
    SetTarget(Span),
    #[error("macro arity mismatch for {name:?}: expected {expected}, got {got}")]
    Arity {
        name: String,
        expected: usize,
        got: usize,
        span: Span,
    },
    #[error("macro expansion exceeded {0} iterations (possible recursive macro)")]
    ExpansionLimit(u32, Span),
}

impl MacroError {
    pub fn span(&self) -> Option<Span> {
        match self {
            MacroError::Duplicate(_, s)
            | MacroError::DuplicateParam(_, s)
            | MacroError::InvalidName(_, s)
            | MacroError::BuiltinShadow(_, s)
            | MacroError::SetTarget(s)
            | MacroError::Arity { span: s, .. }
            | MacroError::ExpansionLimit(_, s) => Some(*s),
        }
    }
}

struct Hygiene {
    used_names: HashSet<String>,
    counter: u64,
}

impl Hygiene {
    fn fresh_name(&mut self, name: &str) -> String {
        loop {
            let candidate = format!("__risp_macro{}_{}", self.counter, name);
            self.counter += 1;
            if self.used_names.insert(candidate.clone()) {
                return candidate;
            }
        }
    }
}

/// Expand all macros in `prog` in place. Removes `DefMacro` items.
pub fn expand(prog: &mut Program) -> Result<(), MacroError> {
    if !prog
        .items
        .iter()
        .any(|it| matches!(it, TopLevel::DefMacro(_)))
    {
        return Ok(());
    }
    let mut top_level_names = HashSet::new();
    collect_top_level_names(prog, &mut top_level_names);
    let mut used_names = HashSet::new();
    collect_program_names(prog, &mut used_names);

    let mut macros: HashMap<String, MacroDef> = HashMap::new();
    let mut kept = Vec::with_capacity(prog.items.len());
    for it in prog.items.drain(..) {
        match it {
            TopLevel::DefMacro(m) => {
                if macros.contains_key(&m.name) {
                    return Err(MacroError::Duplicate(m.name, m.span));
                }
                if builtins::is_special_form(&m.name) {
                    return Err(MacroError::InvalidName(m.name, m.span));
                }
                if builtins::is_builtin(&m.name) {
                    return Err(MacroError::BuiltinShadow(m.name, m.span));
                }
                if builtins::is_type_keyword(&m.name) || builtins::is_internal_name(&m.name) {
                    return Err(MacroError::InvalidName(m.name, m.span));
                }
                if top_level_names.contains(&m.name) {
                    return Err(MacroError::InvalidName(m.name, m.span));
                }
                {
                    let mut seen_params = HashSet::new();
                    for p in &m.params {
                        if !seen_params.insert(p.as_str()) {
                            return Err(MacroError::DuplicateParam(p.clone(), m.span));
                        }
                    }
                }
                macros.insert(m.name.clone(), m);
            }
            other => kept.push(other),
        }
    }
    prog.items = kept;

    if macros.is_empty() {
        return Ok(());
    }

    let mut hygiene = Hygiene {
        used_names,
        counter: 0,
    };

    for it in &mut prog.items {
        match it {
            TopLevel::Function(f) => expand_expr(&mut f.body, &macros, 0, &mut hygiene)?,
            TopLevel::GenericFunction(g) => expand_expr(&mut g.body, &macros, 0, &mut hygiene)?,
            TopLevel::Const(c) => expand_expr(&mut c.value, &macros, 0, &mut hygiene)?,
            TopLevel::Impl(ib) => {
                for m in &mut ib.methods {
                    expand_expr(&mut m.body, &macros, 0, &mut hygiene)?;
                }
            }
            TopLevel::Struct(_)
            | TopLevel::Enum(_)
            | TopLevel::Extern(_)
            | TopLevel::Trait(_)
            | TopLevel::DefMacro(_)
            | TopLevel::Module { .. }
            | TopLevel::Import { .. }
            | TopLevel::Reexport { .. } => {}
        }
    }
    Ok(())
}

fn expand_expr(
    expr: &mut Expr,
    macros: &HashMap<String, MacroDef>,
    depth: u32,
    hygiene: &mut Hygiene,
) -> Result<(), MacroError> {
    match &mut expr.kind {
        ExprKind::Lit(_) | ExprKind::Var(_) | ExprKind::Break => {}
        ExprKind::If {
            cond,
            then_branch,
            else_branch,
        } => {
            expand_expr(cond, macros, depth, hygiene)?;
            expand_expr(then_branch, macros, depth, hygiene)?;
            expand_expr(else_branch, macros, depth, hygiene)?;
        }
        ExprKind::Let { bindings, body } => {
            for b in bindings.iter_mut() {
                expand_expr(&mut b.value, macros, depth, hygiene)?;
            }
            expand_expr(body, macros, depth, hygiene)?;
        }
        ExprKind::Do(exprs) => {
            for e in exprs.iter_mut() {
                expand_expr(e, macros, depth, hygiene)?;
            }
        }
        ExprKind::Cast { expr: inner, .. } => expand_expr(inner, macros, depth, hygiene)?,
        ExprKind::Set { value, .. } => expand_expr(value, macros, depth, hygiene)?,
        ExprKind::SetField { base, value, .. } => {
            expand_expr(base, macros, depth, hygiene)?;
            expand_expr(value, macros, depth, hygiene)?;
        }
        ExprKind::While { cond, body } => {
            expand_expr(cond, macros, depth, hygiene)?;
            expand_expr(body, macros, depth, hygiene)?;
        }
        ExprKind::Loop { body } => expand_expr(body, macros, depth, hygiene)?,
        ExprKind::ArrayLit { elems, .. } => {
            for e in elems.iter_mut() {
                expand_expr(e, macros, depth, hygiene)?;
            }
        }
        ExprKind::BoxOf { expr } => expand_expr(expr, macros, depth, hygiene)?,
        ExprKind::VecNew { .. } => {}
        ExprKind::Field { base, .. } => expand_expr(base, macros, depth, hygiene)?,
        ExprKind::Match { scrutinee, arms } => {
            expand_expr(scrutinee, macros, depth, hygiene)?;
            for arm in arms.iter_mut() {
                expand_expr(&mut arm.body, macros, depth, hygiene)?;
            }
        }
        ExprKind::Call { callee, args } => {
            if let Some(mac) = macros.get(callee.as_str()) {
                if args.len() != mac.params.len() {
                    return Err(MacroError::Arity {
                        name: callee.clone(),
                        expected: mac.params.len(),
                        got: args.len(),
                        span: expr.span,
                    });
                }
                if depth >= MAX_EXPAND_DEPTH {
                    return Err(MacroError::ExpansionLimit(MAX_EXPAND_DEPTH, expr.span));
                }
                let mut expanded_args = std::mem::take(args);
                for arg in &mut expanded_args {
                    expand_expr(arg, macros, depth, hygiene)?;
                }
                let arguments: HashMap<&str, &Expr> = mac
                    .params
                    .iter()
                    .map(String::as_str)
                    .zip(expanded_args.iter())
                    .collect();
                let mut scopes = Vec::new();
                let instantiated =
                    instantiate_expr(&mac.template, &arguments, &mut scopes, hygiene)?;
                let mut expanded = instantiated;
                // Preserve call-site span on the outermost substituted form.
                expanded.span = expr.span;
                *expr = expanded;
                expand_expr(expr, macros, depth + 1, hygiene)?;
                return Ok(());
            }
            for a in args.iter_mut() {
                expand_expr(a, macros, depth, hygiene)?;
            }
        }
    }
    Ok(())
}

/// Instantiate `template` with already-expanded macro arguments and a scope
/// stack mapping template-introduced binder names to fresh names.
fn instantiate_expr(
    expr: &Expr,
    arguments: &HashMap<&str, &Expr>,
    scopes: &mut Vec<HashMap<String, String>>,
    hygiene: &mut Hygiene,
) -> Result<Expr, MacroError> {
    let span = expr.span;
    let kind = match &expr.kind {
        ExprKind::Lit(lit) => ExprKind::Lit(lit.clone()),
        ExprKind::Var(name) => {
            if let Some(mapped) = scopes.iter().rev().find_map(|scope| scope.get(name)) {
                ExprKind::Var(mapped.clone())
            } else if let Some(argument) = arguments.get(name.as_str()) {
                return Ok((*argument).clone());
            } else {
                ExprKind::Var(name.clone())
            }
        }
        ExprKind::If {
            cond,
            then_branch,
            else_branch,
        } => ExprKind::If {
            cond: Box::new(instantiate_expr(cond, arguments, scopes, hygiene)?),
            then_branch: Box::new(instantiate_expr(then_branch, arguments, scopes, hygiene)?),
            else_branch: Box::new(instantiate_expr(else_branch, arguments, scopes, hygiene)?),
        },
        ExprKind::Let { bindings, body } => {
            scopes.push(HashMap::new());
            let mut new_bindings = Vec::with_capacity(bindings.len());
            for binding in bindings {
                let value = instantiate_expr(&binding.value, arguments, scopes, hygiene)?;
                let fresh = hygiene.fresh_name(&binding.name);
                scopes
                    .last_mut()
                    .expect("let scope was just pushed")
                    .insert(binding.name.clone(), fresh.clone());
                new_bindings.push(Binding {
                    name: fresh,
                    ty: binding.ty.clone(),
                    value,
                    span: binding.span,
                });
            }
            let body = instantiate_expr(body, arguments, scopes, hygiene)?;
            scopes.pop();
            ExprKind::Let {
                bindings: new_bindings,
                body: Box::new(body),
            }
        }
        ExprKind::Do(exprs) => ExprKind::Do(
            exprs
                .iter()
                .map(|e| instantiate_expr(e, arguments, scopes, hygiene))
                .collect::<Result<Vec<_>, _>>()?,
        ),
        ExprKind::Cast { ty, expr: inner } => ExprKind::Cast {
            ty: ty.clone(),
            expr: Box::new(instantiate_expr(inner, arguments, scopes, hygiene)?),
        },
        ExprKind::Set { name, value } => {
            let target = if let Some(mapped) = scopes.iter().rev().find_map(|scope| scope.get(name))
            {
                mapped.clone()
            } else if let Some(argument) = arguments.get(name.as_str()) {
                match &argument.kind {
                    ExprKind::Var(argument_name) => argument_name.clone(),
                    _ => return Err(MacroError::SetTarget(span)),
                }
            } else {
                name.clone()
            };
            ExprKind::Set {
                name: target,
                value: Box::new(instantiate_expr(value, arguments, scopes, hygiene)?),
            }
        }
        ExprKind::SetField { base, field, value } => ExprKind::SetField {
            base: Box::new(instantiate_expr(base, arguments, scopes, hygiene)?),
            field: field.clone(),
            value: Box::new(instantiate_expr(value, arguments, scopes, hygiene)?),
        },
        ExprKind::While { cond, body } => ExprKind::While {
            cond: Box::new(instantiate_expr(cond, arguments, scopes, hygiene)?),
            body: Box::new(instantiate_expr(body, arguments, scopes, hygiene)?),
        },
        ExprKind::Loop { body } => ExprKind::Loop {
            body: Box::new(instantiate_expr(body, arguments, scopes, hygiene)?),
        },
        ExprKind::Break => ExprKind::Break,
        ExprKind::ArrayLit { elem_ty, elems } => ExprKind::ArrayLit {
            elem_ty: elem_ty.clone(),
            elems: elems
                .iter()
                .map(|e| instantiate_expr(e, arguments, scopes, hygiene))
                .collect::<Result<Vec<_>, _>>()?,
        },
        ExprKind::BoxOf { expr: inner } => ExprKind::BoxOf {
            expr: Box::new(instantiate_expr(inner, arguments, scopes, hygiene)?),
        },
        ExprKind::VecNew { elem_ty } => ExprKind::VecNew {
            elem_ty: elem_ty.clone(),
        },
        ExprKind::Field { base, field } => ExprKind::Field {
            base: Box::new(instantiate_expr(base, arguments, scopes, hygiene)?),
            field: field.clone(),
        },
        ExprKind::Match { scrutinee, arms } => {
            let scrutinee = instantiate_expr(scrutinee, arguments, scopes, hygiene)?;
            let mut new_arms = Vec::with_capacity(arms.len());
            for arm in arms {
                let mut scope = HashMap::new();
                let binding = match &arm.binding {
                    Some(binder) => {
                        let fresh = hygiene.fresh_name(binder);
                        scope.insert(binder.clone(), fresh.clone());
                        Some(fresh)
                    }
                    None => None,
                };
                scopes.push(scope);
                let body = instantiate_expr(&arm.body, arguments, scopes, hygiene)?;
                scopes.pop();
                new_arms.push(MatchArm {
                    variant: arm.variant.clone(),
                    binding,
                    body,
                    span: arm.span,
                });
            }
            ExprKind::Match {
                scrutinee: Box::new(scrutinee),
                arms: new_arms,
            }
        }
        ExprKind::Call { callee, args } => ExprKind::Call {
            callee: callee.clone(),
            args: args
                .iter()
                .map(|a| instantiate_expr(a, arguments, scopes, hygiene))
                .collect::<Result<Vec<_>, _>>()?,
        },
    };
    Ok(Expr::new(kind, span))
}

/// Collect names of non-macro top-level definitions that macros must not shadow.
fn collect_top_level_names(prog: &Program, names: &mut HashSet<String>) {
    for it in &prog.items {
        match it {
            TopLevel::Function(f) => {
                names.insert(f.name.clone());
            }
            TopLevel::GenericFunction(g) => {
                names.insert(g.name.clone());
            }
            TopLevel::Const(c) => {
                names.insert(c.name.clone());
            }
            TopLevel::Struct(s) => {
                names.insert(s.name.clone());
            }
            TopLevel::Enum(e) => {
                names.insert(e.name.clone());
                for v in &e.variants {
                    names.insert(v.name.clone());
                }
            }
            TopLevel::Extern(e) => {
                names.insert(e.name.clone());
            }
            TopLevel::Trait(t) => {
                names.insert(t.name.clone());
                for m in &t.methods {
                    names.insert(m.name.clone());
                }
            }
            TopLevel::Impl(ib) => {
                for m in &ib.methods {
                    names.insert(m.name.clone());
                }
            }
            TopLevel::DefMacro(_)
            | TopLevel::Module { .. }
            | TopLevel::Import { .. }
            | TopLevel::Reexport { .. } => {}
        }
    }
}

/// Collect every identifier appearing anywhere in the program so generated
/// names cannot collide with user identifiers or previously generated names.
fn collect_program_names(prog: &Program, names: &mut HashSet<String>) {
    for it in &prog.items {
        match it {
            TopLevel::Function(f) => {
                names.insert(f.name.clone());
                collect_params(&f.params, names);
                collect_type_names(&f.ret, names);
                collect_expr_names(&f.body, names);
            }
            TopLevel::GenericFunction(g) => {
                names.insert(g.name.clone());
                for (tp, bound) in &g.type_params {
                    names.insert(tp.clone());
                    if let Some(bound) = bound {
                        names.insert(bound.clone());
                    }
                }
                collect_params(&g.params, names);
                collect_type_names(&g.ret, names);
                collect_expr_names(&g.body, names);
            }
            TopLevel::Const(c) => {
                names.insert(c.name.clone());
                collect_type_names(&c.ty, names);
                collect_expr_names(&c.value, names);
            }
            TopLevel::Struct(s) => {
                names.insert(s.name.clone());
                for f in &s.fields {
                    names.insert(f.name.clone());
                    collect_type_names(&f.ty, names);
                }
            }
            TopLevel::Enum(e) => {
                names.insert(e.name.clone());
                for v in &e.variants {
                    names.insert(v.name.clone());
                    if let Some(payload) = &v.payload {
                        collect_type_names(payload, names);
                    }
                }
            }
            TopLevel::Extern(e) => {
                names.insert(e.name.clone());
                collect_params(&e.params, names);
                collect_type_names(&e.ret, names);
            }
            TopLevel::Trait(t) => {
                names.insert(t.name.clone());
                for m in &t.methods {
                    names.insert(m.name.clone());
                    collect_params(&m.params, names);
                    collect_type_names(&m.ret, names);
                }
            }
            TopLevel::Impl(ib) => {
                collect_type_names(&ib.for_ty, names);
                for m in &ib.methods {
                    names.insert(m.name.clone());
                    collect_params(&m.params, names);
                    collect_type_names(&m.ret, names);
                    collect_expr_names(&m.body, names);
                }
            }
            TopLevel::DefMacro(m) => {
                names.insert(m.name.clone());
                for p in &m.params {
                    names.insert(p.clone());
                }
                collect_expr_names(&m.template, names);
            }
            TopLevel::Module { name, .. } | TopLevel::Import { name, .. } => {
                names.insert(name.clone());
            }
            TopLevel::Reexport { target, alias, .. } => {
                names.insert(target.clone());
                if let Some(alias) = alias {
                    names.insert(alias.clone());
                }
            }
        }
    }
}

fn collect_params(params: &[Param], names: &mut HashSet<String>) {
    for p in params {
        names.insert(p.name.clone());
        collect_type_names(&p.ty, names);
    }
}

fn collect_type_names(ty: &Type, names: &mut HashSet<String>) {
    match ty {
        Type::Named(name) => {
            names.insert(name.clone());
        }
        Type::Array { elem, .. } => collect_type_names(elem, names),
        Type::Ref(inner) | Type::Box(inner) | Type::Rc(inner) | Type::Weak(inner) => {
            collect_type_names(inner, names);
        }
        Type::Vec { elem } => collect_type_names(elem, names),
        Type::I32 | Type::I64 | Type::F32 | Type::F64 | Type::Bool | Type::Str | Type::Unit => {}
    }
}

fn collect_expr_names(expr: &Expr, names: &mut HashSet<String>) {
    match &expr.kind {
        ExprKind::Lit(_) | ExprKind::Break => {}
        ExprKind::Var(name) => {
            names.insert(name.clone());
        }
        ExprKind::If {
            cond,
            then_branch,
            else_branch,
        } => {
            collect_expr_names(cond, names);
            collect_expr_names(then_branch, names);
            collect_expr_names(else_branch, names);
        }
        ExprKind::Let { bindings, body } => {
            for b in bindings {
                names.insert(b.name.clone());
                collect_type_names(&b.ty, names);
                collect_expr_names(&b.value, names);
            }
            collect_expr_names(body, names);
        }
        ExprKind::Do(exprs) => {
            for e in exprs {
                collect_expr_names(e, names);
            }
        }
        ExprKind::Cast { ty, expr } => {
            collect_type_names(ty, names);
            collect_expr_names(expr, names);
        }
        ExprKind::Set { name, value } => {
            names.insert(name.clone());
            collect_expr_names(value, names);
        }
        ExprKind::SetField { base, field, value } => {
            collect_expr_names(base, names);
            names.insert(field.clone());
            collect_expr_names(value, names);
        }
        ExprKind::While { cond, body } => {
            collect_expr_names(cond, names);
            collect_expr_names(body, names);
        }
        ExprKind::Loop { body } => collect_expr_names(body, names),
        ExprKind::ArrayLit { elem_ty, elems } => {
            collect_type_names(elem_ty, names);
            for e in elems {
                collect_expr_names(e, names);
            }
        }
        ExprKind::BoxOf { expr } => collect_expr_names(expr, names),
        ExprKind::VecNew { elem_ty } => collect_type_names(elem_ty, names),
        ExprKind::Field { base, field } => {
            collect_expr_names(base, names);
            names.insert(field.clone());
        }
        ExprKind::Match { scrutinee, arms } => {
            collect_expr_names(scrutinee, names);
            for arm in arms {
                names.insert(arm.variant.clone());
                if let Some(binding) = &arm.binding {
                    names.insert(binding.clone());
                }
                collect_expr_names(&arm.body, names);
            }
        }
        ExprKind::Call { callee, args } => {
            names.insert(callee.clone());
            for a in args {
                collect_expr_names(a, names);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser;

    fn expand_src(src: &str) -> Result<Program, MacroError> {
        let mut prog = parser::parse(src).unwrap();
        expand(&mut prog)?;
        Ok(prog)
    }

    fn expand_ok(src: &str) -> Program {
        expand_src(src).unwrap()
    }

    fn main_body(prog: &Program) -> &Expr {
        prog.items
            .iter()
            .find_map(|it| match it {
                TopLevel::Function(f) if f.name == "main" => Some(&f.body),
                _ => None,
            })
            .expect("expected main function")
    }

    #[test]
    fn expand_when_macro() {
        let src = r#"
(defmacro when [cond body]
  (if cond body (do)))

(defn main [] -> i32
  (do
    (when true 1)
    0))
"#;
        let prog = expand_ok(src);
        assert!(
            prog.items
                .iter()
                .all(|it| !matches!(it, TopLevel::DefMacro(_)))
        );
        let body = main_body(&prog);
        let ExprKind::Do(exprs) = &body.kind else {
            panic!("expected do");
        };
        assert!(matches!(exprs[0].kind, ExprKind::If { .. }));
    }

    #[test]
    fn macro_arity_error() {
        let src = r#"
(defmacro when [cond body]
  (if cond body (do)))

(defn main [] -> i32
  (when true))
"#;
        let mut prog = parser::parse(src).unwrap();
        let err = expand(&mut prog).unwrap_err();
        assert!(matches!(
            err,
            MacroError::Arity {
                expected: 2,
                got: 1,
                ..
            }
        ));
    }

    #[test]
    fn let_binder_does_not_capture_call_site_variable() {
        let prog = expand_ok(
            r#"
(defmacro add-temp [v]
  (let [x: i32 10] (+ x v)))

(defn main [] -> i32
  (let [x: i32 2] (add-temp x)))
"#,
        );
        let body = main_body(&prog);
        let ExprKind::Let {
            bindings: outer,
            body: inner,
        } = &body.kind
        else {
            panic!("expected outer let");
        };
        assert_eq!(outer[0].name, "x");
        let ExprKind::Let {
            bindings: inner_bindings,
            body: inner_body,
        } = &inner.kind
        else {
            panic!("expected macro-introduced let");
        };
        let fresh = &inner_bindings[0].name;
        assert_ne!(fresh, "x");
        assert!(fresh.starts_with("__risp_macro"));
        let ExprKind::Call { callee, args } = &inner_body.kind else {
            panic!("expected call in macro let body");
        };
        assert_eq!(callee, "+");
        assert!(matches!(&args[0].kind, ExprKind::Var(name) if name == fresh));
        assert!(matches!(&args[1].kind, ExprKind::Var(name) if name == "x"));
    }

    #[test]
    fn sequential_let_bindings_use_fresh_names() {
        let prog = expand_ok(
            r#"
(defmacro read-later []
  (let [x: i32 1, y: i32 x] y))

(defn main [] -> i32
  (let [x: i32 2] (read-later)))
"#,
        );
        let body = main_body(&prog);
        let ExprKind::Let { body: inner, .. } = &body.kind else {
            panic!("expected outer let");
        };
        let ExprKind::Let {
            bindings,
            body: inner_body,
        } = &inner.kind
        else {
            panic!("expected macro-introduced let");
        };
        assert_eq!(bindings.len(), 2);
        let x_fresh = &bindings[0].name;
        let y_fresh = &bindings[1].name;
        assert_ne!(x_fresh, "x");
        assert_ne!(y_fresh, "y");
        assert_ne!(x_fresh, y_fresh);
        assert!(matches!(&bindings[1].value.kind, ExprKind::Var(name) if name == x_fresh));
        assert!(matches!(&inner_body.kind, ExprKind::Var(name) if name == y_fresh));
    }

    #[test]
    fn template_binder_shadows_macro_param() {
        let prog = expand_ok(
            r#"
(defmacro shadow [x]
  (let [x: i32 x] x))

(defn main [] -> i32 (shadow 5))
"#,
        );
        let body = main_body(&prog);
        let ExprKind::Let {
            bindings,
            body: inner,
        } = &body.kind
        else {
            panic!("expected macro-introduced let");
        };
        let fresh = &bindings[0].name;
        assert_ne!(fresh, "x");
        assert!(fresh.starts_with("__risp_macro"));
        let ExprKind::Lit(Lit::Int(value, _)) = &bindings[0].value.kind else {
            panic!("expected literal macro argument in binding value");
        };
        assert_eq!(*value, 5);
        assert!(matches!(&inner.kind, ExprKind::Var(name) if name == fresh));
    }

    #[test]
    fn match_arm_binder_is_fresh() {
        let prog = expand_ok(
            r#"
(enum Opt
  None
  Some i32)

(defmacro match-some [e]
  (match e
    (Some x (+ x 1))
    (None 0)))

(defn main [] -> i32
  (let [x: i32 7] (match-some (Some 3))))
"#,
        );
        let body = main_body(&prog);
        let ExprKind::Let { body: inner, .. } = &body.kind else {
            panic!("expected outer let");
        };
        let ExprKind::Match { scrutinee, arms } = &inner.kind else {
            panic!("expected match");
        };
        assert!(matches!(
            &scrutinee.kind,
            ExprKind::Call { callee, args }
                if callee == "Some"
                    && matches!(&args[0].kind, ExprKind::Lit(Lit::Int(3, _)))
        ));
        assert_eq!(arms.len(), 2);
        let Some(fresh) = &arms[0].binding else {
            panic!("expected match binding");
        };
        assert_ne!(fresh, "x");
        assert!(fresh.starts_with("__risp_macro"));
        assert!(arms[1].binding.is_none());
        let ExprKind::Call { callee, args } = &arms[0].body.kind else {
            panic!("expected call in match arm");
        };
        assert_eq!(callee, "+");
        assert!(matches!(&args[0].kind, ExprKind::Var(name) if name == fresh));
    }

    #[test]
    fn set_param_targets_call_site_variable() {
        let prog = expand_ok(
            r#"
(defmacro bump [v]
  (set! v (+ v 1)))

(defn main [] -> i32
  (let [x: i32 1]
    (do (bump x) x)))
"#,
        );
        let body = main_body(&prog);
        let ExprKind::Let { body: inner, .. } = &body.kind else {
            panic!("expected outer let");
        };
        let ExprKind::Do(exprs) = &inner.kind else {
            panic!("expected do");
        };
        let ExprKind::Set { name, value } = &exprs[0].kind else {
            panic!("expected set!");
        };
        assert_eq!(name, "x");
        let ExprKind::Call { callee, args } = &value.kind else {
            panic!("expected call in set! value");
        };
        assert_eq!(callee, "+");
        assert!(matches!(&args[0].kind, ExprKind::Var(n) if n == "x"));
        assert!(matches!(&exprs[1].kind, ExprKind::Var(n) if n == "x"));
    }

    #[test]
    fn set_rejects_non_variable_argument() {
        let err = expand_src(
            r#"
(defmacro bump [v]
  (set! v (+ v 1)))

(defn main [] -> i32
  (bump 1))
"#,
        )
        .unwrap_err();
        assert!(matches!(err, MacroError::SetTarget(_)));
    }

    #[test]
    fn set_targets_fresh_template_binder() {
        let prog = expand_ok(
            r#"
(defmacro bump-local []
  (let [x: i32 0]
    (do (set! x (+ x 1)) x)))

(defn main [] -> i32 (bump-local))
"#,
        );
        let body = main_body(&prog);
        let ExprKind::Let {
            bindings,
            body: inner,
        } = &body.kind
        else {
            panic!("expected macro-introduced let");
        };
        let fresh = &bindings[0].name;
        assert!(fresh.starts_with("__risp_macro"));
        let ExprKind::Do(exprs) = &inner.kind else {
            panic!("expected do");
        };
        let ExprKind::Set { name, value } = &exprs[0].kind else {
            panic!("expected set!");
        };
        assert_eq!(name, fresh);
        let ExprKind::Call { args, .. } = &value.kind else {
            panic!("expected call in set! value");
        };
        assert!(matches!(&args[0].kind, ExprKind::Var(n) if n == fresh));
        assert!(matches!(&exprs[1].kind, ExprKind::Var(n) if n == fresh));
    }

    #[test]
    fn macro_arguments_expand_before_substitution() {
        let prog = expand_ok(
            r#"
(defmacro x-var [] x)
(defmacro assign-one [v] (set! v 1))

(defn main [] -> i32
  (let [x: i32 0]
    (do (assign-one (x-var)) x)))
"#,
        );
        let body = main_body(&prog);
        let ExprKind::Let { body: inner, .. } = &body.kind else {
            panic!("expected outer let");
        };
        let ExprKind::Do(exprs) = &inner.kind else {
            panic!("expected do");
        };
        let ExprKind::Set { name, .. } = &exprs[0].kind else {
            panic!("expected set!");
        };
        assert_eq!(name, "x");
    }

    #[test]
    fn nested_macros_expand() {
        let prog = expand_ok(
            r#"
(defmacro twice [x] (+ x x))
(defmacro choose [cond body] (if cond (twice body) (do)))

(defn main [] -> i32 (choose true 3))
"#,
        );
        let body = main_body(&prog);
        let ExprKind::If { then_branch, .. } = &body.kind else {
            panic!("expected if");
        };
        let ExprKind::Call { callee, args } = &then_branch.kind else {
            panic!("expected call");
        };
        assert_eq!(callee, "+");
        assert!(matches!(&args[0].kind, ExprKind::Lit(Lit::Int(3, _))));
        assert!(matches!(&args[1].kind, ExprKind::Lit(Lit::Int(3, _))));
    }

    #[test]
    fn duplicate_macro_params_are_rejected() {
        let err = expand_src("(defmacro dup [x x] x)").unwrap_err();
        assert!(matches!(&err, MacroError::DuplicateParam(name, _) if name == "x"));
    }

    #[test]
    fn macro_name_collisions_are_rejected() {
        let err = expand_src("(defmacro if [x] x)").unwrap_err();
        assert!(matches!(&err, MacroError::InvalidName(name, _) if name == "if"));

        let err = expand_src("(defmacro println [x] x)").unwrap_err();
        assert!(matches!(&err, MacroError::BuiltinShadow(name, _) if name == "println"));

        let err = expand_src("(defmacro Box [x] x)").unwrap_err();
        assert!(matches!(&err, MacroError::InvalidName(name, _) if name == "Box"));

        let err = expand_src("(defmacro __risp_bad [x] x)").unwrap_err();
        assert!(matches!(&err, MacroError::InvalidName(name, _) if name == "__risp_bad"));

        let err = expand_src("(defmacro risp_hack [x] x)").unwrap_err();
        assert!(matches!(&err, MacroError::InvalidName(name, _) if name == "risp_hack"));

        let err = expand_src("(defn foo [] -> i32 0) (defmacro foo [] 1)").unwrap_err();
        assert!(matches!(&err, MacroError::InvalidName(name, _) if name == "foo"));

        let err = expand_src("(defmacro m [] 1) (defmacro m [] 2)").unwrap_err();
        assert!(matches!(&err, MacroError::Duplicate(name, _) if name == "m"));
    }

    #[test]
    fn recursive_macro_hits_expansion_limit() {
        let err =
            expand_src("(defmacro recur [] (recur)) (defn main [] -> i32 (recur))").unwrap_err();
        assert!(matches!(err, MacroError::ExpansionLimit(_, _)));
    }

    #[test]
    fn set_field_keeps_field_name_literal_under_macro_expansion() {
        let prog = expand_ok(
            r#"
(defmacro set-x [p v] (set-field! p x v))
(defmacro ignore-arg-as-field [x] (set-field! p x 1))
(struct Point [x: i32, y: i32])
(defn main [] -> i32
  (let [p: Point (Point 0 0)]
    (do
      (set-x p 5)
      (ignore-arg-as-field 99)
      (+ (field p x) (field p y)))))
"#,
        );
        let body = main_body(&prog);
        let ExprKind::Let { body: inner, .. } = &body.kind else {
            panic!("expected let");
        };
        let ExprKind::Do(exprs) = &inner.kind else {
            panic!("expected do");
        };
        let ExprKind::SetField { base, field, value } = &exprs[0].kind else {
            panic!("expected set-field!");
        };
        assert!(matches!(&base.kind, ExprKind::Var(name) if name == "p"));
        assert_eq!(field, "x");
        assert!(matches!(&value.kind, ExprKind::Lit(Lit::Int(5, _))));

        let ExprKind::SetField { base, field, value } = &exprs[1].kind else {
            panic!("expected set-field!");
        };
        assert!(matches!(&base.kind, ExprKind::Var(name) if name == "p"));
        assert_eq!(field, "x");
        assert!(matches!(&value.kind, ExprKind::Lit(Lit::Int(1, _))));
    }
}
