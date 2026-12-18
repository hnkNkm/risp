//! Type checker.

use crate::ast::*;
use crate::builtins::{self, Builtin, Operands};
use std::collections::{BTreeMap, HashMap, HashSet};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum TypeError {
    #[error("undefined variable {0:?}")]
    UndefinedVar(String, Span),
    #[error("undefined function {0:?}")]
    UndefinedFn(String, Span),
    #[error("undefined type {0:?}")]
    UndefinedType(String, Span),
    #[error("type mismatch: expected {expected}, found {found}")]
    Mismatch {
        expected: Type,
        found: Type,
        span: Span,
    },
    #[error("arity mismatch for {name:?}: expected {expected}, got {got}")]
    Arity {
        name: String,
        expected: usize,
        got: usize,
        span: Span,
    },
    #[error("operator {op:?} cannot be applied to {ty}")]
    BadOperand { op: String, ty: Type, span: Span },
    #[error("integer literal does not fit type {0}")]
    IntLitOverflow(Type, Span),
    #[error("cannot cast from {from} to {to}")]
    BadCast { from: Type, to: Type, span: Span },
    #[error("duplicate definition of {0:?}")]
    Duplicate(String, Span),
    #[error("name {0:?} is reserved and cannot be used as a definition")]
    ReservedName(String, Span),
    #[error("duplicate parameter name {0:?}")]
    DuplicateParam(String, Span),
    #[error("const initializer must be a literal")]
    ConstNotLiteral(Span),
    #[error("cannot assign to constant {0:?}")]
    AssignConst(String, Span),
    #[error("cannot assign to reference local {0:?}")]
    AssignRef(String, Span),
    #[error("array element type {0} is not supported")]
    BadArrayElem(Type, Span),
    #[error("array index {index} out of bounds for array of length {len}")]
    ArrayIndexOutOfBounds { index: i64, len: u32, span: Span },
    #[error(
        "ADT field/payload type {0} is not supported (named types must be wrapped in Box/Rc/Weak)"
    )]
    BadAdtField(Type, Span),
    #[error("`unit` cannot be used as {what}")]
    InvalidUnitPosition { what: &'static str, span: Span },
    #[error("unknown field {0:?} on type {1}")]
    UnknownField(String, Type, Span),
    #[error("field access requires a struct, found {0}")]
    FieldOnNonStruct(Type, Span),
    #[error("match requires an enum, found {0}")]
    MatchNonEnum(Type, Span),
    #[error("unknown variant {0:?}")]
    UnknownVariant(String, Span),
    #[error("variant {0:?} belongs to {1}, not {2}")]
    VariantWrongEnum(String, String, String, Span),
    #[error("match is not exhaustive (missing {0:?})")]
    MatchNonExhaustive(String, Span),
    #[error("duplicate match arm for variant {0:?}")]
    MatchDuplicateArm(String, Span),
    #[error("unit variant {0:?} must not bind a value")]
    MatchUnitBinding(String, Span),
    #[error("payload variant {0:?} requires a binding")]
    MatchMissingBinding(String, Span),
    #[error("struct {0:?} must have at least one field")]
    EmptyStruct(String, Span),
    #[error("enum {0:?} must have at least one variant")]
    EmptyEnum(String, Span),
    #[error("`break` outside of loop")]
    BreakOutsideLoop(Span),
    #[error("unsupported extern ABI {0:?} (only \"C\" is supported)")]
    BadExternAbi(String, Span),
    #[error("extern parameter/return type {0} is not supported")]
    BadExternType(Type, Span),
    #[error("missing impl of trait {trait_name} for {ty}")]
    MissingImpl {
        trait_name: String,
        ty: Type,
        span: Span,
    },
    #[error("duplicate impl of trait {trait_name} for {ty}")]
    DuplicateImpl {
        trait_name: String,
        ty: Type,
        span: Span,
    },
    #[error("method {0:?} is not a member of trait {1}")]
    MethodNotInTrait(String, String, Span),
    #[error("impl of trait {trait_name} for {ty} is missing method {method:?}")]
    MissingImplMethod {
        trait_name: String,
        method: String,
        ty: Type,
        span: Span,
    },
    #[error("trait {trait_name} method {method:?} must take bare `self` as its first parameter")]
    InvalidTraitMethodReceiver {
        trait_name: String,
        method: String,
        span: Span,
    },
    #[error(
        "impl of trait {trait_name} for {ty} method {method:?} must take bare `self` as its first parameter"
    )]
    InvalidImplMethodReceiver {
        trait_name: String,
        method: String,
        ty: Type,
        span: Span,
    },
    #[error("ambiguous trait method name {0:?} (method names must be unique across traits)")]
    AmbiguousTraitMethod(String, Span),
    #[error("trait method name {0:?} collides with builtin or special form")]
    TraitMethodNameCollision(String, Span),
    #[error("undefined trait {0:?}")]
    UndefinedTrait(String, Span),
    #[error("trait method call requires at least one argument (receiver)")]
    TraitCallNoReceiver(Span),
    #[error("cannot infer type parameter {0:?}")]
    InferTypeParam(String, Span),
    #[error("generic instantiation limit exceeded for function {name:?}: {detail}")]
    GenericInstantiationLimit {
        name: String,
        detail: String,
        span: Span,
    },
    #[error("use of moved value {0:?}")]
    UseAfterMove(String, Span),
    #[error("cannot return a reference type (no lifetimes yet)")]
    CannotReturnRef(Span),
    #[error("cannot move out of a reference")]
    MoveOutOfRef(Span),
    #[error("cannot move {0:?} while it is borrowed")]
    MoveWhileBorrowed(String, Span),
    #[error("cannot mutate {0:?} while it is borrowed")]
    MutateWhileBorrowed(String, Span),
    #[error("cannot assign to {0:?} while it is borrowed")]
    AssignWhileBorrowed(String, Span),
    #[error("reference to {local:?} would outlive the borrowed local")]
    RefOutlivesSource { local: String, span: Span },
    #[error("cannot shadow local {0:?} while it is borrowed")]
    BorrowShadowed(String, Span),
    #[error("main must have signature [] -> i32, found {found}")]
    InvalidMainSignature { found: String, span: Span },
    #[error("vget cannot copy move element {0}; use vpop! or vget-ref")]
    VecGetMoveElem(Type, Span),
    #[error("vget-ref requires a local Vec variable, not a temporary expression")]
    VecGetRefTemporary(Span),
    #[error("rc-deref of a named payload requires a local Rc variable, not a temporary expression")]
    RcDerefTemporary(Span),
    #[error("rc-deref cannot move payload type {0} out of shared Rc")]
    RcDerefMovePayload(Type, Span),
    #[error("set-field! requires a local struct place, not a temporary expression")]
    SetFieldTemporary(Span),
    #[error("set-field! cannot target {0}: expected a mutable struct place")]
    SetFieldTarget(Type, Span),
    #[error("missing main function")]
    NoMain,
}

impl TypeError {
    /// Returns the source span for this error, if it has one.
    pub fn span(&self) -> Option<Span> {
        match self {
            TypeError::UndefinedVar(_, s)
            | TypeError::UndefinedFn(_, s)
            | TypeError::UndefinedType(_, s)
            | TypeError::Mismatch { span: s, .. }
            | TypeError::Arity { span: s, .. }
            | TypeError::BadOperand { span: s, .. }
            | TypeError::IntLitOverflow(_, s)
            | TypeError::BadCast { span: s, .. }
            | TypeError::Duplicate(_, s)
            | TypeError::ReservedName(_, s)
            | TypeError::DuplicateParam(_, s)
            | TypeError::ConstNotLiteral(s)
            | TypeError::AssignConst(_, s)
            | TypeError::AssignRef(_, s)
            | TypeError::BadArrayElem(_, s)
            | TypeError::ArrayIndexOutOfBounds { span: s, .. }
            | TypeError::BadAdtField(_, s)
            | TypeError::InvalidUnitPosition { span: s, .. }
            | TypeError::UnknownField(_, _, s)
            | TypeError::FieldOnNonStruct(_, s)
            | TypeError::MatchNonEnum(_, s)
            | TypeError::UnknownVariant(_, s)
            | TypeError::VariantWrongEnum(_, _, _, s)
            | TypeError::MatchNonExhaustive(_, s)
            | TypeError::MatchDuplicateArm(_, s)
            | TypeError::MatchUnitBinding(_, s)
            | TypeError::MatchMissingBinding(_, s)
            | TypeError::EmptyStruct(_, s)
            | TypeError::EmptyEnum(_, s)
            | TypeError::BreakOutsideLoop(s)
            | TypeError::BadExternAbi(_, s)
            | TypeError::BadExternType(_, s)
            | TypeError::MissingImpl { span: s, .. }
            | TypeError::DuplicateImpl { span: s, .. }
            | TypeError::MethodNotInTrait(_, _, s)
            | TypeError::MissingImplMethod { span: s, .. }
            | TypeError::InvalidTraitMethodReceiver { span: s, .. }
            | TypeError::InvalidImplMethodReceiver { span: s, .. }
            | TypeError::AmbiguousTraitMethod(_, s)
            | TypeError::TraitMethodNameCollision(_, s)
            | TypeError::UndefinedTrait(_, s)
            | TypeError::TraitCallNoReceiver(s)
            | TypeError::InferTypeParam(_, s)
            | TypeError::GenericInstantiationLimit { span: s, .. }
            | TypeError::UseAfterMove(_, s)
            | TypeError::CannotReturnRef(s)
            | TypeError::MoveOutOfRef(s)
            | TypeError::MoveWhileBorrowed(_, s)
            | TypeError::MutateWhileBorrowed(_, s)
            | TypeError::AssignWhileBorrowed(_, s)
            | TypeError::RefOutlivesSource { span: s, .. }
            | TypeError::BorrowShadowed(_, s)
            | TypeError::InvalidMainSignature { span: s, .. }
            | TypeError::VecGetMoveElem(_, s)
            | TypeError::VecGetRefTemporary(s)
            | TypeError::RcDerefTemporary(s)
            | TypeError::RcDerefMovePayload(_, s)
            | TypeError::SetFieldTemporary(s)
            | TypeError::SetFieldTarget(_, s) => Some(*s),
            TypeError::NoMain => None,
        }
    }
}

/// Identifier for a shared borrow token in a function check.
type BorrowTokenId = u64;

/// One shared borrow token. A token stays active while at least one `Ref`
/// local or temporary expression result owns it.
#[derive(Debug, Clone)]
struct BorrowToken {
    source: String,
    owners: usize,
}

/// Per-function borrow token table. Each function body check (including each
/// generic instantiation) gets its own table so token names never collide
/// across nested checks.
#[derive(Debug, Default)]
struct BorrowCtx {
    next_id: BorrowTokenId,
    tokens: BTreeMap<BorrowTokenId, BorrowToken>,
}

impl BorrowCtx {
    fn fresh_token(&mut self, source: String) -> BorrowTokenId {
        let id = self.next_id;
        self.next_id += 1;
        self.tokens.insert(id, BorrowToken { source, owners: 1 });
        id
    }

    fn share(&mut self, id: BorrowTokenId) -> BorrowTokenId {
        if let Some(token) = self.tokens.get_mut(&id) {
            token.owners += 1;
        }
        id
    }

    fn share_all(&mut self, ids: &[BorrowTokenId]) -> Vec<BorrowTokenId> {
        ids.iter().map(|&id| self.share(id)).collect()
    }

    fn release(&mut self, id: BorrowTokenId) {
        let remove = if let Some(token) = self.tokens.get_mut(&id) {
            token.owners = token.owners.saturating_sub(1);
            token.owners == 0
        } else {
            false
        };
        if remove {
            self.tokens.remove(&id);
        }
    }

    fn release_all(&mut self, ids: &[BorrowTokenId]) {
        for &id in ids {
            self.release(id);
        }
    }

    fn is_source_borrowed(&self, source: &str) -> bool {
        self.tokens.values().any(|token| token.source == source)
    }

    fn sources_of(&self, ids: &[BorrowTokenId]) -> Vec<String> {
        let mut sources = Vec::new();
        for id in ids {
            if let Some(token) = self.tokens.get(id) {
                push_unique(&mut sources, &token.source);
            }
        }
        sources
    }

    /// Merge ownership of `src` into `dst`, releasing duplicate shares that
    /// represent the same token reached through multiple branches.
    fn merge_tokens(&mut self, dst: &mut Vec<BorrowTokenId>, src: &[BorrowTokenId]) {
        for &id in src {
            if dst.contains(&id) {
                self.release(id);
            } else {
                dst.push(id);
            }
        }
    }
}

/// Local binding with move and borrow tracking.
#[derive(Debug, Clone)]
struct Local {
    ty: Type,
    moved: bool,
    /// Borrow tokens owned by this `Ref` local. Empty for non-`Ref` locals and
    /// for `Ref` parameters whose source is unknown.
    borrow_tokens: Vec<BorrowTokenId>,
}

impl Local {
    fn new(ty: Type) -> Self {
        Self {
            ty,
            moved: false,
            borrow_tokens: Vec::new(),
        }
    }
}

type Env = HashMap<String, Local>;

/// Provenance of an expression result: borrow tokens owned by a resulting
/// `Ref` value. Callers either transfer ownership (let binding) or release the
/// tokens when the value is consumed.
#[derive(Debug, Default, Clone)]
struct ExprInfo {
    tokens: Vec<BorrowTokenId>,
}

fn push_unique(v: &mut Vec<String>, s: &str) {
    if !v.iter().any(|x| x == s) {
        v.push(s.to_string());
    }
}

/// How a value is consumed at an expression position.
#[derive(Clone, Copy, PartialEq, Eq)]
enum UseMode {
    /// Value is consumed (moves Named locals).
    Move,
    /// Place is only borrowed / projected (field, `borrow`); does not move.
    Ref,
}

fn is_move_type(ty: &Type) -> bool {
    matches!(ty, Type::Named(_) | Type::Box(_) | Type::Vec { .. })
}

fn named_struct_of(ty: &Type) -> Option<&str> {
    match ty {
        Type::Named(n) => Some(n.as_str()),
        Type::Ref(inner) => match inner.as_ref() {
            Type::Named(n) => Some(n.as_str()),
            _ => None,
        },
        _ => None,
    }
}

/// Like `expect`, but reports move-out-of-ref when Owned Named is required and `&T` is given.
fn expect_arg(expected: &Type, found: &Type, span: Span) -> Result<(), TypeError> {
    if expected == found {
        return Ok(());
    }
    if is_move_type(expected)
        && let Type::Ref(inner) = found
        && inner.as_ref() == expected
    {
        return Err(TypeError::MoveOutOfRef(span));
    }
    Err(TypeError::Mismatch {
        expected: expected.clone(),
        found: found.clone(),
        span,
    })
}

/// The parser encodes a bare `self` receiver as a param named `self`, with the
/// `unit` placeholder type and a span covering only the `self` token.
fn is_bare_self(param: &Param) -> bool {
    param.name == "self"
        && param.ty == Type::Unit
        && param.span.end.saturating_sub(param.span.start) == "self".len()
}

fn contains_ref(ty: &Type) -> bool {
    match ty {
        Type::Ref(_) => true,
        Type::Array { elem, .. }
        | Type::Box(elem)
        | Type::Vec { elem }
        | Type::Rc(elem)
        | Type::Weak(elem) => contains_ref(elem),
        _ => false,
    }
}

fn contains_array(ty: &Type) -> bool {
    match ty {
        Type::Array { .. } => true,
        Type::Ref(inner) | Type::Box(inner) | Type::Rc(inner) | Type::Weak(inner) => {
            contains_array(inner)
        }
        Type::Vec { elem } => contains_array(elem),
        _ => false,
    }
}

/// Whether `ty` contains any generic type parameter name, including inside
/// wrapper constructors.
fn contains_type_param(ty: &Type, type_params: &HashSet<String>) -> bool {
    match ty {
        Type::Named(n) => type_params.contains(n),
        Type::Array { elem, .. }
        | Type::Ref(elem)
        | Type::Box(elem)
        | Type::Vec { elem }
        | Type::Rc(elem)
        | Type::Weak(elem) => contains_type_param(elem, type_params),
        _ => false,
    }
}

/// Validate array placement in a concrete type: elements must be supported
/// scalar/bool types, and arrays cannot be wrapped in Box/Rc/Weak/Vec.
fn validate_array_type_positions(ty: &Type, span: Span) -> Result<(), TypeError> {
    match ty {
        Type::Array { elem, .. } => {
            if !elem.is_array_elem_allowed() {
                return Err(TypeError::BadArrayElem((**elem).clone(), span));
            }
            validate_array_type_positions(elem, span)
        }
        Type::Vec { elem } => {
            if !elem.is_vec_elem_allowed() {
                return Err(TypeError::BadOperand {
                    op: "Vec".into(),
                    ty: elem.as_ref().clone(),
                    span,
                });
            }
            validate_array_type_positions(elem, span)
        }
        Type::Box(inner) => {
            if contains_array(inner) {
                return Err(TypeError::BadOperand {
                    op: "Box".into(),
                    ty: inner.as_ref().clone(),
                    span,
                });
            }
            validate_array_type_positions(inner, span)
        }
        Type::Rc(inner) => {
            if contains_array(inner) {
                return Err(TypeError::BadOperand {
                    op: "Rc".into(),
                    ty: inner.as_ref().clone(),
                    span,
                });
            }
            validate_array_type_positions(inner, span)
        }
        Type::Weak(inner) => {
            if contains_array(inner) {
                return Err(TypeError::BadOperand {
                    op: "Weak".into(),
                    ty: inner.as_ref().clone(),
                    span,
                });
            }
            validate_array_type_positions(inner, span)
        }
        Type::Ref(inner) => validate_array_type_positions(inner, span),
        _ => Ok(()),
    }
}

fn reject_ref_return(ty: &Type, span: Span) -> Result<(), TypeError> {
    if contains_ref(ty) {
        Err(TypeError::CannotReturnRef(span))
    } else {
        Ok(())
    }
}

fn contains_unit(ty: &Type) -> bool {
    match ty {
        Type::Unit => true,
        Type::Array { elem, .. }
        | Type::Ref(elem)
        | Type::Box(elem)
        | Type::Vec { elem }
        | Type::Rc(elem)
        | Type::Weak(elem) => contains_unit(elem),
        _ => false,
    }
}

fn reject_unit_value_type(ty: &Type, span: Span, what: &'static str) -> Result<(), TypeError> {
    if contains_unit(ty) {
        Err(TypeError::InvalidUnitPosition { what, span })
    } else {
        Ok(())
    }
}

fn check_duplicate_params(params: &[Param]) -> Result<(), TypeError> {
    let mut seen = HashSet::new();
    for p in params {
        if !seen.insert(p.name.as_str()) {
            return Err(TypeError::DuplicateParam(p.name.clone(), p.span));
        }
    }
    Ok(())
}

fn check_reserved_name(name: &str, span: Span) -> Result<(), TypeError> {
    if builtins::is_reserved_name(name) {
        Err(TypeError::ReservedName(name.to_string(), span))
    } else {
        Ok(())
    }
}

/// Injectively encode one component of an LLVM symbol name. ASCII
/// alphanumerics are kept; every other UTF-8 byte becomes `_xx` (lowercase
/// hex). The encoded bytes are prefixed with their decimal length and `_`, so
/// concatenated components parse unambiguously even though escapes contain
/// `_` and identifiers may contain `-`/`_`/`/`.
fn encode_symbol_component(s: &str) -> String {
    let mut escaped = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() {
            escaped.push(b as char);
        } else {
            use std::fmt::Write;
            let _ = write!(escaped, "_{b:02x}");
        }
    }
    format!("{}_{}", escaped.len(), escaped)
}

/// Mangle an impl method to a unique LLVM / fn-table name.
pub fn mangle_method(trait_name: &str, ty: &Type, method: &str) -> String {
    format!(
        "__risp_method_{}{}{}",
        encode_symbol_component(trait_name),
        encode_symbol_component(&ty.to_string()),
        encode_symbol_component(method)
    )
}

/// Mangle a monomorphized generic function.
pub fn mangle_mono(name: &str, tys: &[Type]) -> String {
    let mut mangled = format!("__risp_mono_{}", encode_symbol_component(name));
    for ty in tys {
        mangled.push_str(&encode_symbol_component(&ty.to_string()));
    }
    mangled
}

#[derive(Debug, Clone)]
pub struct FnSig {
    pub params: Vec<Type>,
    pub ret: Type,
}

#[derive(Debug, Clone)]
pub struct VariantInfo {
    pub enum_name: String,
    pub tag: u32,
    pub payload: Option<Type>,
}

/// Maximum nesting depth of a type argument accepted when instantiating a
/// generic function. A primitive type has depth 1; each wrapper such as
/// `Box`, `Rc`, `Weak`, `&`, `Vec`, or `Array` adds 1.
const MAX_GENERIC_TYPE_DEPTH: usize = 16;

/// Maximum number of monomorphized generic function instances created in a
/// single type-check.
const MAX_GENERIC_INSTANCES: usize = 128;

/// Nesting depth of a type: 1 for primitives/named types, +1 per wrapper.
fn type_depth(ty: &Type) -> usize {
    match ty {
        Type::Array { elem, .. }
        | Type::Ref(elem)
        | Type::Box(elem)
        | Type::Vec { elem }
        | Type::Rc(elem)
        | Type::Weak(elem) => 1 + type_depth(elem),
        _ => 1,
    }
}

pub struct TypeCk {
    pub fns: HashMap<String, FnSig>,
    pub consts: HashMap<String, Type>,
    pub structs: HashMap<String, StructDef>,
    pub enums: HashMap<String, EnumDef>,
    /// Variant constructor name -> info
    pub variants: HashMap<String, VariantInfo>,
    /// Names declared via `(extern "C" …)`.
    pub externs: HashMap<String, FnSig>,
    /// Trait name -> definition
    pub traits: HashMap<String, TraitDef>,
    /// Trait method name -> owning trait name (globally unique in MVP)
    pub trait_methods: HashMap<String, String>,
    /// (trait_name, for_ty) that have an impl
    pub impls: HashSet<(String, Type)>,
    /// Generic function templates (not in `fns` until monomorphized).
    generic_fns: HashMap<String, GenericFunction>,
    /// Already-emitted monomorphizations: (generic name, type args) -> mangled name.
    mono_cache: HashMap<(String, Vec<Type>), String>,
    /// Concrete functions produced by monomorphization (appended to Program).
    mono_fns: Vec<Function>,
    /// Nesting depth of `while` / `loop` while checking expressions.
    loop_depth: usize,
}

impl TypeCk {
    pub fn new() -> Self {
        Self {
            fns: HashMap::new(),
            consts: HashMap::new(),
            structs: HashMap::new(),
            enums: HashMap::new(),
            variants: HashMap::new(),
            externs: HashMap::new(),
            traits: HashMap::new(),
            trait_methods: HashMap::new(),
            impls: HashSet::new(),
            generic_fns: HashMap::new(),
            mono_cache: HashMap::new(),
            mono_fns: Vec::new(),
            loop_depth: 0,
        }
    }

    fn is_extern_type_ok(ty: &Type) -> bool {
        matches!(
            ty,
            Type::I32 | Type::I64 | Type::F32 | Type::F64 | Type::Bool | Type::Str | Type::Unit
        )
    }

    pub fn check(&mut self, prog: &mut Program) -> Result<(), TypeError> {
        self.check_ex(prog, true)
    }

    /// Type-check a program. When `require_main` is false (REPL definitions),
    /// a missing `main` is allowed; a present `main` must still be `[] -> i32`.
    pub fn check_ex(&mut self, prog: &mut Program, require_main: bool) -> Result<(), TypeError> {
        self.fns.clear();
        self.consts.clear();
        self.structs.clear();
        self.enums.clear();
        self.variants.clear();
        self.externs.clear();
        self.traits.clear();
        self.trait_methods.clear();
        self.impls.clear();
        self.generic_fns.clear();
        self.mono_cache.clear();
        self.mono_fns.clear();

        // Pass 1: register all struct/enum type names first so fields and
        // payloads can reference types declared later in the file (directly
        // behind allowed wrappers such as `Box`/`Rc`/`Weak`, or recursively).
        for it in &prog.items {
            match it {
                TopLevel::Struct(s) => {
                    self.register_name(&s.name, s.span)?;
                    self.structs.insert(s.name.clone(), s.clone());
                }
                TopLevel::Enum(e) => {
                    self.register_name(&e.name, e.span)?;
                    self.enums.insert(e.name.clone(), e.clone());
                }
                _ => {}
            }
        }

        // Pass 2: validate fields/payloads and register enum variants now that
        // every declared type name is visible.
        for it in &prog.items {
            match it {
                TopLevel::Struct(s) => {
                    if s.fields.is_empty() {
                        return Err(TypeError::EmptyStruct(s.name.clone(), s.span));
                    }
                    let mut seen = HashSet::new();
                    for f in &s.fields {
                        if !seen.insert(f.name.clone()) {
                            return Err(TypeError::Duplicate(f.name.clone(), f.span));
                        }
                        if !f.ty.is_adt_field_allowed() {
                            return Err(TypeError::BadAdtField(f.ty.clone(), f.span));
                        }
                        self.resolve_type(&f.ty, f.span)?;
                    }
                }
                TopLevel::Enum(e) => {
                    if e.variants.is_empty() {
                        return Err(TypeError::EmptyEnum(e.name.clone(), e.span));
                    }
                    let mut seen = HashSet::new();
                    for (i, v) in e.variants.iter().enumerate() {
                        if !seen.insert(v.name.clone()) {
                            return Err(TypeError::Duplicate(v.name.clone(), v.span));
                        }
                        self.register_name(&v.name, v.span)?;
                        if let Some(p) = &v.payload {
                            if !p.is_adt_field_allowed() {
                                return Err(TypeError::BadAdtField(p.clone(), v.span));
                            }
                            self.resolve_type(p, v.span)?;
                        }
                        self.variants.insert(
                            v.name.clone(),
                            VariantInfo {
                                enum_name: e.name.clone(),
                                tag: i as u32,
                                payload: v.payload.clone(),
                            },
                        );
                    }
                }
                _ => {}
            }
        }

        // Collect traits (method names must be globally unique across traits).
        for it in &prog.items {
            if let TopLevel::Trait(t) = it {
                self.register_name(&t.name, t.span)?;
                let mut seen_methods = HashSet::new();
                for m in &t.methods {
                    if !seen_methods.insert(m.name.clone()) {
                        return Err(TypeError::Duplicate(m.name.clone(), m.span));
                    }
                    if builtins::is_builtin(&m.name) || builtins::is_special_form(&m.name) {
                        return Err(TypeError::TraitMethodNameCollision(m.name.clone(), m.span));
                    }
                    if self.trait_methods.contains_key(&m.name) {
                        return Err(TypeError::AmbiguousTraitMethod(m.name.clone(), m.span));
                    }
                    self.register_name(&m.name, m.span)?;
                    check_duplicate_params(&m.params)?;
                    match m.params.first() {
                        Some(p) if is_bare_self(p) => {}
                        _ => {
                            return Err(TypeError::InvalidTraitMethodReceiver {
                                trait_name: t.name.clone(),
                                method: m.name.clone(),
                                span: m.span,
                            });
                        }
                    }
                    for p in &m.params[1..] {
                        self.resolve_type(&p.ty, p.span)?;
                        reject_unit_value_type(&p.ty, p.span, "a parameter type")?;
                    }
                    self.resolve_type(&m.ret, m.span)?;
                    reject_ref_return(&m.ret, m.span)?;
                    self.trait_methods.insert(m.name.clone(), t.name.clone());
                }
                self.traits.insert(t.name.clone(), t.clone());
            }
        }

        // Collect function / generic / const signatures.
        for it in &prog.items {
            match it {
                TopLevel::Function(f) => {
                    self.register_name(&f.name, f.span)?;
                    check_duplicate_params(&f.params)?;
                    for p in &f.params {
                        self.resolve_type(&p.ty, p.span)?;
                        reject_unit_value_type(&p.ty, p.span, "a parameter type")?;
                    }
                    self.resolve_type(&f.ret, f.span)?;
                    reject_ref_return(&f.ret, f.span)?;
                    let sig = FnSig {
                        params: f.params.iter().map(|p| p.ty.clone()).collect(),
                        ret: f.ret.clone(),
                    };
                    self.fns.insert(f.name.clone(), sig);
                }
                TopLevel::GenericFunction(g) => {
                    self.register_name(&g.name, g.span)?;
                    let mut tp_names: HashSet<String> = HashSet::new();
                    for (name, bound) in &g.type_params {
                        if !tp_names.insert(name.clone()) {
                            return Err(TypeError::Duplicate(name.clone(), g.span));
                        }
                        if let Some(trait_name) = bound
                            && !self.traits.contains_key(trait_name)
                        {
                            return Err(TypeError::UndefinedTrait(trait_name.clone(), g.span));
                        }
                    }
                    check_duplicate_params(&g.params)?;
                    for p in &g.params {
                        self.resolve_type_with_params(&p.ty, p.span, &tp_names)?;
                        reject_unit_value_type(&p.ty, p.span, "a parameter type")?;
                    }
                    self.resolve_type_with_params(&g.ret, g.span, &tp_names)?;
                    reject_ref_return(&g.ret, g.span)?;
                    self.generic_fns.insert(g.name.clone(), g.clone());
                }
                TopLevel::Extern(e) => {
                    if e.abi != "C" {
                        return Err(TypeError::BadExternAbi(e.abi.clone(), e.span));
                    }
                    self.register_name(&e.name, e.span)?;
                    check_duplicate_params(&e.params)?;
                    for p in &e.params {
                        reject_unit_value_type(&p.ty, p.span, "a parameter type")?;
                        if !Self::is_extern_type_ok(&p.ty) {
                            return Err(TypeError::BadExternType(p.ty.clone(), p.span));
                        }
                        if matches!(p.ty, Type::Named(_)) {
                            return Err(TypeError::BadExternType(p.ty.clone(), p.span));
                        }
                    }
                    if !Self::is_extern_type_ok(&e.ret) {
                        return Err(TypeError::BadExternType(e.ret.clone(), e.span));
                    }
                    if matches!(e.ret, Type::Named(_) | Type::Array { .. }) {
                        return Err(TypeError::BadExternType(e.ret.clone(), e.span));
                    }
                    let sig = FnSig {
                        params: e.params.iter().map(|p| p.ty.clone()).collect(),
                        ret: e.ret.clone(),
                    };
                    self.fns.insert(e.name.clone(), sig.clone());
                    self.externs.insert(e.name.clone(), sig);
                }
                TopLevel::Const(c) => {
                    self.register_name(&c.name, c.span)?;
                    self.resolve_type(&c.ty, c.span)?;
                    self.consts.insert(c.name.clone(), c.ty.clone());
                }
                TopLevel::Struct(_) | TopLevel::Enum(_) | TopLevel::Trait(_) => {}
                TopLevel::Impl(_)
                | TopLevel::DefMacro(_)
                | TopLevel::Module { .. }
                | TopLevel::Import { .. }
                | TopLevel::Reexport { .. } => {}
            }
        }

        // Collect impls: match trait sigs, fill self type, register mangled fns.
        for it in &mut prog.items {
            if let TopLevel::Impl(ib) = it {
                let trait_def = self
                    .traits
                    .get(&ib.trait_name)
                    .cloned()
                    .ok_or_else(|| TypeError::UndefinedTrait(ib.trait_name.clone(), ib.span))?;
                self.resolve_type(&ib.for_ty, ib.span)?;
                reject_unit_value_type(&ib.for_ty, ib.span, "a trait impl target")?;
                let key = (ib.trait_name.clone(), ib.for_ty.clone());
                if !self.impls.insert(key) {
                    return Err(TypeError::DuplicateImpl {
                        trait_name: ib.trait_name.clone(),
                        ty: ib.for_ty.clone(),
                        span: ib.span,
                    });
                }

                let mut impl_methods: HashSet<String> = HashSet::new();
                for m in &mut ib.methods {
                    if !impl_methods.insert(m.name.clone()) {
                        return Err(TypeError::Duplicate(m.name.clone(), m.span));
                    }
                    if builtins::is_builtin(&m.name) || builtins::is_special_form(&m.name) {
                        return Err(TypeError::TraitMethodNameCollision(m.name.clone(), m.span));
                    }
                    check_reserved_name(&m.name, m.span)?;
                    check_duplicate_params(&m.params)?;
                    let Some(tsig) = trait_def.methods.iter().find(|t| t.name == m.name) else {
                        return Err(TypeError::MethodNotInTrait(
                            m.name.clone(),
                            ib.trait_name.clone(),
                            m.span,
                        ));
                    };
                    if m.params.len() != tsig.params.len() {
                        return Err(TypeError::Arity {
                            name: m.name.clone(),
                            expected: tsig.params.len(),
                            got: m.params.len(),
                            span: m.span,
                        });
                    }
                    if m.ret != tsig.ret {
                        return Err(TypeError::Mismatch {
                            expected: tsig.ret.clone(),
                            found: m.ret.clone(),
                            span: m.span,
                        });
                    }
                    // Fill self / first param type from `for T` after validating
                    // that the impl method takes a bare `self` receiver.
                    let first_is_bare_self = m.params.first().map(is_bare_self).unwrap_or(false);
                    if !first_is_bare_self {
                        let span = m.params.first().map(|p| p.span).unwrap_or(m.span);
                        return Err(TypeError::InvalidImplMethodReceiver {
                            trait_name: ib.trait_name.clone(),
                            method: m.name.clone(),
                            ty: ib.for_ty.clone(),
                            span,
                        });
                    }
                    m.params[0].ty = ib.for_ty.clone();
                    for (i, p) in m.params.iter().enumerate() {
                        if i == 0 && p.name == "self" {
                            continue;
                        }
                        reject_unit_value_type(&p.ty, p.span, "a parameter type")?;
                        // Non-self params must match trait (after trait self is abstract).
                        let tp = &tsig.params[i];
                        if (i > 0 || tp.name != "self") && p.ty != tp.ty {
                            return Err(TypeError::Mismatch {
                                expected: tp.ty.clone(),
                                found: p.ty.clone(),
                                span: p.span,
                            });
                        }
                        self.resolve_type(&p.ty, p.span)?;
                    }
                    self.resolve_type(&m.ret, m.span)?;
                    reject_ref_return(&m.ret, m.span)?;

                    let mangled = mangle_method(&ib.trait_name, &ib.for_ty, &m.name);
                    let sig = FnSig {
                        params: m.params.iter().map(|p| p.ty.clone()).collect(),
                        ret: m.ret.clone(),
                    };
                    self.fns.insert(mangled, sig);
                }

                for tsig in &trait_def.methods {
                    if !impl_methods.contains(&tsig.name) {
                        return Err(TypeError::MissingImplMethod {
                            trait_name: ib.trait_name.clone(),
                            method: tsig.name.clone(),
                            ty: ib.for_ty.clone(),
                            span: ib.span,
                        });
                    }
                }
            }
        }

        // ensure main exists with signature `[] -> i32` (optional in REPL)
        let main_def = prog.items.iter().find_map(|it| match it {
            TopLevel::Function(f) if f.name == "main" => Some((
                f.params
                    .iter()
                    .map(|p| format!("{}: {}", p.name, p.ty))
                    .collect::<Vec<_>>(),
                f.ret.clone(),
                f.span,
                false,
            )),
            TopLevel::GenericFunction(g) if g.name == "main" => Some((
                g.params
                    .iter()
                    .map(|p| format!("{}: {}", p.name, p.ty))
                    .collect::<Vec<_>>(),
                g.ret.clone(),
                g.span,
                true,
            )),
            TopLevel::Extern(e) if e.name == "main" => Some((
                e.params
                    .iter()
                    .map(|p| format!("{}: {}", p.name, p.ty))
                    .collect::<Vec<_>>(),
                e.ret.clone(),
                e.span,
                false,
            )),
            _ => None,
        });
        match main_def {
            Some((params, ret, span, is_generic)) => {
                if !is_generic && params.is_empty() && ret == Type::I32 {
                    // valid `main`
                } else {
                    let found = if is_generic {
                        format!("generic [{}] -> {}", params.join(", "), ret)
                    } else {
                        format!("[{}] -> {}", params.join(", "), ret)
                    };
                    return Err(TypeError::InvalidMainSignature { found, span });
                }
            }
            None if require_main => return Err(TypeError::NoMain),
            None => {}
        }

        for it in &mut prog.items {
            match it {
                TopLevel::Function(f) => {
                    let mut env: Env = HashMap::new();
                    for p in &f.params {
                        env.insert(p.name.clone(), Local::new(p.ty.clone()));
                    }
                    let mut borrows = BorrowCtx::default();
                    let body_span = f.body.span;
                    let body_ty =
                        self.check_expr(&mut f.body, &mut env, &mut borrows, UseMode::Move)?;
                    expect(&f.ret, &body_ty, body_span)?;
                    debug_assert!(
                        borrows.tokens.is_empty(),
                        "leaked borrow tokens: {borrows:?}"
                    );
                }
                TopLevel::Impl(ib) => {
                    for m in &mut ib.methods {
                        let mut env: Env = HashMap::new();
                        for p in &m.params {
                            env.insert(p.name.clone(), Local::new(p.ty.clone()));
                        }
                        let mut borrows = BorrowCtx::default();
                        let body_span = m.body.span;
                        let body_ty =
                            self.check_expr(&mut m.body, &mut env, &mut borrows, UseMode::Move)?;
                        expect(&m.ret, &body_ty, body_span)?;
                        debug_assert!(
                            borrows.tokens.is_empty(),
                            "leaked borrow tokens: {borrows:?}"
                        );
                    }
                }
                TopLevel::Const(c) => {
                    if !matches!(c.value.kind, ExprKind::Lit(_)) {
                        return Err(TypeError::ConstNotLiteral(c.value.span));
                    }
                    let mut env: Env = HashMap::new();
                    let mut borrows = BorrowCtx::default();
                    let val_span = c.value.span;
                    let ty =
                        self.check_expr(&mut c.value, &mut env, &mut borrows, UseMode::Move)?;
                    expect(&c.ty, &ty, val_span)?;
                    debug_assert!(
                        borrows.tokens.is_empty(),
                        "leaked borrow tokens: {borrows:?}"
                    );
                }
                TopLevel::Struct(_)
                | TopLevel::Enum(_)
                | TopLevel::Extern(_)
                | TopLevel::Trait(_)
                | TopLevel::GenericFunction(_)
                | TopLevel::DefMacro(_)
                | TopLevel::Module { .. }
                | TopLevel::Import { .. }
                | TopLevel::Reexport { .. } => {}
            }
        }

        // Emit monomorphized functions so codegen sees them as normal Functions.
        for f in self.mono_fns.drain(..) {
            prog.items.push(TopLevel::Function(f));
        }
        Ok(())
    }

    fn register_name(&self, name: &str, span: Span) -> Result<(), TypeError> {
        check_reserved_name(name, span)?;
        if self.fns.contains_key(name)
            || self.consts.contains_key(name)
            || self.structs.contains_key(name)
            || self.enums.contains_key(name)
            || self.variants.contains_key(name)
            || self.externs.contains_key(name)
            || self.traits.contains_key(name)
            || self.trait_methods.contains_key(name)
            || self.generic_fns.contains_key(name)
        {
            return Err(TypeError::Duplicate(name.to_string(), span));
        }
        Ok(())
    }

    fn resolve_type(&self, ty: &Type, span: Span) -> Result<(), TypeError> {
        validate_array_type_positions(ty, span)?;
        match ty {
            Type::Named(n) => {
                if self.structs.contains_key(n) || self.enums.contains_key(n) {
                    Ok(())
                } else {
                    Err(TypeError::UndefinedType(n.clone(), span))
                }
            }
            Type::Array { elem, .. } => self.resolve_type(elem, span),
            Type::Ref(inner) => self.resolve_type(inner, span),
            Type::Box(inner) | Type::Rc(inner) | Type::Weak(inner) => {
                self.resolve_type(inner, span)
            }
            Type::Vec { elem } => self.resolve_type(elem, span),
            _ => Ok(()),
        }
    }

    fn resolve_type_with_params(
        &self,
        ty: &Type,
        span: Span,
        type_params: &HashSet<String>,
    ) -> Result<(), TypeError> {
        match ty {
            Type::Named(n) if type_params.contains(n) => Ok(()),
            Type::Named(n) => {
                if self.structs.contains_key(n) || self.enums.contains_key(n) {
                    Ok(())
                } else {
                    Err(TypeError::UndefinedType(n.clone(), span))
                }
            }
            Type::Array { elem, .. } => {
                let elem_is_param =
                    matches!(elem.as_ref(), Type::Named(n) if type_params.contains(n));
                if !elem.is_array_elem_allowed() && !elem_is_param {
                    return Err(TypeError::BadArrayElem((**elem).clone(), span));
                }
                self.resolve_type_with_params(elem, span, type_params)
            }
            Type::Ref(inner) => self.resolve_type_with_params(inner, span, type_params),
            Type::Box(inner) => {
                if contains_array(inner) {
                    return Err(TypeError::BadOperand {
                        op: "Box".into(),
                        ty: inner.as_ref().clone(),
                        span,
                    });
                }
                self.resolve_type_with_params(inner, span, type_params)
            }
            Type::Rc(inner) => {
                if contains_array(inner) {
                    return Err(TypeError::BadOperand {
                        op: "Rc".into(),
                        ty: inner.as_ref().clone(),
                        span,
                    });
                }
                self.resolve_type_with_params(inner, span, type_params)
            }
            Type::Weak(inner) => {
                if contains_array(inner) {
                    return Err(TypeError::BadOperand {
                        op: "Weak".into(),
                        ty: inner.as_ref().clone(),
                        span,
                    });
                }
                self.resolve_type_with_params(inner, span, type_params)
            }
            Type::Vec { elem } => {
                // Generic templates cannot store a type parameter directly in
                // a Vec element: concrete substitution could otherwise smuggle
                // in a move/unsupported element type. Concrete Named elements
                // such as `(Vec Point)` remain allowed.
                if !elem.is_vec_elem_allowed() || contains_type_param(elem, type_params) {
                    return Err(TypeError::BadOperand {
                        op: "Vec".into(),
                        ty: elem.as_ref().clone(),
                        span,
                    });
                }
                self.resolve_type_with_params(elem, span, type_params)
            }
            _ => Ok(()),
        }
    }

    /// Check an expression whose result value is consumed immediately. Any
    /// borrow tokens owned by the result are released after checking.
    fn check_expr(
        &mut self,
        e: &mut Expr,
        env: &mut Env,
        borrows: &mut BorrowCtx,
        mode: UseMode,
    ) -> Result<Type, TypeError> {
        let (ty, info) = self.check_expr_prov(e, env, borrows, mode)?;
        borrows.release_all(&info.tokens);
        Ok(ty)
    }

    /// Check an expression and return the borrow tokens owned by its result.
    /// Callers that keep a resulting `Ref` (let bindings, branch results, call
    /// arguments during the call) transfer or release those tokens explicitly.
    fn check_expr_prov(
        &mut self,
        e: &mut Expr,
        env: &mut Env,
        borrows: &mut BorrowCtx,
        mode: UseMode,
    ) -> Result<(Type, ExprInfo), TypeError> {
        let span = e.span;
        let mut info = ExprInfo::default();
        let ty = match &mut e.kind {
            ExprKind::Lit(l) => {
                let ty = lit_type(l);
                if let Lit::Int(v, _) = l
                    && ty == Type::I32
                    && (*v < i32::MIN as i64 || *v > i32::MAX as i64)
                {
                    return Err(TypeError::IntLitOverflow(Type::I32, span));
                }
                ty
            }
            ExprKind::Var(name) => {
                if let Some(local) = env.get(name) {
                    if local.moved {
                        return Err(TypeError::UseAfterMove(name.clone(), span));
                    }
                    let ty = local.ty.clone();
                    let is_ref = matches!(ty, Type::Ref(_));
                    let tokens = local.borrow_tokens.clone();
                    if mode == UseMode::Move && is_move_type(&ty) {
                        if borrows.is_source_borrowed(name) {
                            return Err(TypeError::MoveWhileBorrowed(name.clone(), span));
                        }
                        env.get_mut(name).unwrap().moved = true;
                    }
                    if is_ref {
                        info.tokens = borrows.share_all(&tokens);
                    }
                    ty
                } else if let Some(t) = self.consts.get(name) {
                    t.clone()
                } else {
                    return Err(TypeError::UndefinedVar(name.clone(), span));
                }
            }
            ExprKind::If {
                cond,
                then_branch,
                else_branch,
            } => {
                let cond_span = cond.span;
                let ct = self.check_expr(cond, env, borrows, UseMode::Move)?;
                expect(&Type::Bool, &ct, cond_span)?;
                let before = env.clone();
                // Codegen evaluates branch results as consumed values; only a
                // place expression can be observed without moving.
                let (tt, tinfo) = self.check_expr_prov(then_branch, env, borrows, UseMode::Move)?;
                let after_then = env.clone();
                *env = before.clone();
                let et_span = else_branch.span;
                let (et, einfo) = self.check_expr_prov(else_branch, env, borrows, UseMode::Move)?;
                let after_else = env.clone();
                *env = before;
                for (name, local) in env.iter_mut() {
                    let a_moved = after_then.get(name).is_some_and(|l| l.moved);
                    let b_moved = after_else.get(name).is_some_and(|l| l.moved);
                    local.moved = a_moved || b_moved;
                }
                if tt != et {
                    return Err(TypeError::Mismatch {
                        expected: tt,
                        found: et,
                        span: et_span,
                    });
                }
                if contains_ref(&tt) {
                    borrows.merge_tokens(&mut info.tokens, &tinfo.tokens);
                    borrows.merge_tokens(&mut info.tokens, &einfo.tokens);
                } else {
                    borrows.release_all(&tinfo.tokens);
                    borrows.release_all(&einfo.tokens);
                }
                tt
            }
            ExprKind::Let { bindings, body } => {
                let mut snapshot: Vec<(String, Option<Local>)> = Vec::new();
                let mut snapshot_names: HashSet<String> = HashSet::new();
                let mut introduced: HashSet<String> = HashSet::new();
                for b in bindings.iter_mut() {
                    self.resolve_type(&b.ty, b.span)?;
                    reject_unit_value_type(&b.ty, b.span, "a local binding type")?;
                    let val_span = b.value.span;
                    let (vt, vinfo) =
                        self.check_expr_prov(&mut b.value, env, borrows, UseMode::Move)?;
                    expect(&b.ty, &vt, val_span)?;
                    if snapshot_names.insert(b.name.clone()) {
                        snapshot.push((b.name.clone(), env.get(&b.name).cloned()));
                    }
                    if let Some(existing) = env.get(&b.name) {
                        if borrows.is_source_borrowed(&b.name) {
                            return Err(TypeError::BorrowShadowed(b.name.clone(), b.span));
                        }
                        if introduced.contains(&b.name) {
                            // An earlier binding in this same `let` is shadowed;
                            // its `Ref` borrow tokens end here.
                            let old_tokens = existing.borrow_tokens.clone();
                            borrows.release_all(&old_tokens);
                        }
                    }
                    let mut local = Local::new(b.ty.clone());
                    if matches!(b.ty, Type::Ref(_)) {
                        // Transfer ownership of the result's borrow tokens to
                        // the new Ref local.
                        local.borrow_tokens = vinfo.tokens;
                    } else {
                        borrows.release_all(&vinfo.tokens);
                    }
                    env.insert(b.name.clone(), local);
                    introduced.insert(b.name.clone());
                }
                let (bt, binfo) = self.check_expr_prov(body, env, borrows, UseMode::Move)?;
                for src in borrows.sources_of(&binfo.tokens) {
                    if introduced.contains(&src) {
                        return Err(TypeError::RefOutlivesSource {
                            local: src,
                            span: body.span,
                        });
                    }
                }
                // Release tokens owned by Ref locals leaving this scope. Body
                // result tokens keep their own ownership shares, so a Ref alias
                // returned from the body survives with the result's share.
                let mut introduced_names: Vec<String> = introduced.iter().cloned().collect();
                introduced_names.sort();
                for name in &introduced_names {
                    let tokens = env
                        .get(name)
                        .map(|l| l.borrow_tokens.clone())
                        .unwrap_or_default();
                    borrows.release_all(&tokens);
                }
                for (name, prev) in snapshot {
                    match prev {
                        Some(t) => {
                            env.insert(name, t);
                        }
                        None => {
                            env.remove(&name);
                        }
                    }
                }
                // Any surviving Ref local must still have its borrowed source
                // in scope.
                let mut names: Vec<String> = env.keys().cloned().collect();
                names.sort();
                for name in names {
                    let tokens = env[&name].borrow_tokens.clone();
                    for s in borrows.sources_of(&tokens) {
                        if !env.contains_key(&s) {
                            return Err(TypeError::RefOutlivesSource { local: s, span });
                        }
                    }
                }
                info = binfo;
                bt
            }
            ExprKind::Do(exprs) => {
                let mut last = Type::Unit;
                let mut last_info = ExprInfo::default();
                let n = exprs.len();
                for (i, ex) in exprs.iter_mut().enumerate() {
                    let (t, ei) = self.check_expr_prov(ex, env, borrows, UseMode::Move)?;
                    last = t;
                    if i + 1 == n {
                        last_info = ei;
                    } else {
                        borrows.release_all(&ei.tokens);
                    }
                }
                info = last_info;
                last
            }
            ExprKind::Cast { ty, expr } => {
                let from = self.check_expr(expr, env, borrows, UseMode::Move)?;
                let to = ty.clone();
                if !cast_allowed(&from, &to) {
                    return Err(TypeError::BadCast { from, to, span });
                }
                to
            }
            ExprKind::Set { name, value } => {
                let expected = if let Some(local) = env.get(name) {
                    if matches!(local.ty, Type::Ref(_)) {
                        return Err(TypeError::AssignRef(name.clone(), span));
                    }
                    if borrows.is_source_borrowed(name) {
                        return Err(TypeError::AssignWhileBorrowed(name.clone(), span));
                    }
                    local.ty.clone()
                } else if self.consts.contains_key(name) {
                    return Err(TypeError::AssignConst(name.clone(), span));
                } else {
                    return Err(TypeError::UndefinedVar(name.clone(), span));
                };
                let val_span = value.span;
                let vt = self.check_expr(value, env, borrows, UseMode::Move)?;
                expect(&expected, &vt, val_span)?;
                // Rebind: clear moved state for this local.
                if let Some(local) = env.get_mut(name) {
                    local.moved = false;
                }
                Type::Unit
            }
            ExprKind::SetField { base, field, value } => {
                let base_span = base.span;
                let Some(root) = root_local_name(base).map(str::to_string) else {
                    return Err(TypeError::SetFieldTemporary(base_span));
                };
                if let Some(local) = env.get(&root)
                    && matches!(local.ty, Type::Ref(_) | Type::Rc(_))
                {
                    return Err(TypeError::SetFieldTarget(local.ty.clone(), base_span));
                }
                let bt = self.check_expr(base, env, borrows, UseMode::Ref)?;
                if !env.contains_key(&root) {
                    return Err(TypeError::SetFieldTarget(bt, base_span));
                }
                let Type::Named(struct_name) = bt.clone() else {
                    return Err(TypeError::SetFieldTarget(bt, base_span));
                };
                let Some(field_ty) = self
                    .structs
                    .get(&struct_name)
                    .and_then(|sdef| sdef.fields.iter().find(|f| f.name == *field))
                    .map(|f| f.ty.clone())
                else {
                    if !self.structs.contains_key(&struct_name) {
                        return Err(TypeError::SetFieldTarget(bt, base_span));
                    }
                    return Err(TypeError::UnknownField(field.clone(), bt, span));
                };
                reject_mutate_while_borrowed(base, borrows, base_span)?;
                // Codegen resolves the field pointer before evaluating the
                // value; hold a shared borrow on the root so the value cannot
                // assign, move, shadow, or mutate the target being written.
                let guard = borrows.fresh_token(root);
                let val_span = value.span;
                let vt_res = self.check_expr(value, env, borrows, UseMode::Move);
                borrows.release(guard);
                let vt = vt_res?;
                expect(&field_ty, &vt, val_span)?;
                Type::Unit
            }
            ExprKind::While { cond, body } => {
                let snapshot = snapshot_moved(env);
                let cond_span = cond.span;
                let ct = self.check_expr(cond, env, borrows, UseMode::Move)?;
                expect(&Type::Bool, &ct, cond_span)?;
                reject_loop_carried_moves(&snapshot, env, cond_span)?;
                self.loop_depth += 1;
                let body_res = self.check_expr(body, env, borrows, UseMode::Move);
                self.loop_depth -= 1;
                body_res?;
                reject_loop_carried_moves(&snapshot, env, body.span)?;
                Type::Unit
            }
            ExprKind::Loop { body } => {
                let snapshot = snapshot_moved(env);
                self.loop_depth += 1;
                let body_res = self.check_expr(body, env, borrows, UseMode::Move);
                self.loop_depth -= 1;
                body_res?;
                reject_loop_carried_moves(&snapshot, env, body.span)?;
                Type::Unit
            }
            ExprKind::Break => {
                if self.loop_depth == 0 {
                    return Err(TypeError::BreakOutsideLoop(span));
                }
                Type::Unit
            }
            ExprKind::ArrayLit { elem_ty, elems } => {
                if !elem_ty.is_array_elem_allowed() {
                    return Err(TypeError::BadArrayElem(elem_ty.clone(), span));
                }
                for el in elems.iter_mut() {
                    let s = el.span;
                    let t = self.check_expr(el, env, borrows, UseMode::Move)?;
                    expect(elem_ty, &t, s)?;
                }
                Type::Array {
                    elem: Box::new(elem_ty.clone()),
                    len: elems.len() as u32,
                }
            }
            ExprKind::BoxOf { expr } => {
                let inner = self.check_expr(expr, env, borrows, UseMode::Move)?;
                if matches!(
                    inner,
                    Type::Unit | Type::Array { .. } | Type::Ref(_) | Type::Weak(_)
                ) {
                    return Err(TypeError::BadOperand {
                        op: "box".into(),
                        ty: inner,
                        span,
                    });
                }
                Type::Box(Box::new(inner))
            }
            ExprKind::VecNew { elem_ty } => {
                self.resolve_type(elem_ty, span)?;
                if !elem_ty.is_vec_elem_allowed() {
                    return Err(TypeError::BadOperand {
                        op: "vec".into(),
                        ty: elem_ty.clone(),
                        span,
                    });
                }
                Type::Vec {
                    elem: Box::new(elem_ty.clone()),
                }
            }
            ExprKind::Field { base, field } => {
                // Codegen addresses place bases (local `Var` or `Field` chain
                // rooted at one) in place, but evaluates any other base as an
                // owned temporary in Move mode and drops the rest after field
                // extraction. Match that mode so branch/locals are marked
                // moved instead of being reused after their storage is gone.
                let base_mode = if is_place_expr(base) {
                    UseMode::Ref
                } else {
                    UseMode::Move
                };
                let (bt, mut binfo) = self.check_expr_prov(base, env, borrows, base_mode)?;
                let via_ref = matches!(&bt, Type::Ref(_));
                let Some(n) = named_struct_of(&bt) else {
                    return Err(TypeError::FieldOnNonStruct(bt, span));
                };
                let n = n.to_string();
                let Some(sdef) = self.structs.get(&n) else {
                    return Err(TypeError::FieldOnNonStruct(bt, span));
                };
                let Some(f) = sdef.fields.iter().find(|f| f.name == *field) else {
                    return Err(TypeError::UnknownField(field.clone(), bt, span));
                };
                let field_ty = f.ty.clone();
                if is_move_type(&field_ty) {
                    if via_ref {
                        return Err(TypeError::MoveOutOfRef(span));
                    }
                    // A field projected as a place (outer `UseMode::Ref`, e.g.
                    // receiver of `vpush!`/`vlen`) is borrowed, not moved.
                    if mode == UseMode::Move {
                        mark_place_base_moved(base.as_ref(), env, borrows, span)?;
                    }
                }
                if contains_ref(&field_ty) {
                    info.tokens = std::mem::take(&mut binfo.tokens);
                } else {
                    borrows.release_all(&binfo.tokens);
                }
                field_ty
            }
            ExprKind::Match { scrutinee, arms } => {
                let (ty, minfo) = self.check_match(scrutinee, arms, env, borrows, span)?;
                info = minfo;
                ty
            }
            ExprKind::Call { callee, args } => {
                self.check_call(callee, args, env, borrows, span, &mut info.tokens)?
            }
        };
        e.ty = Some(ty.clone());
        Ok((ty, info))
    }

    fn check_match(
        &mut self,
        scrutinee: &mut Expr,
        arms: &mut [MatchArm],
        env: &mut Env,
        borrows: &mut BorrowCtx,
        span: Span,
    ) -> Result<(Type, ExprInfo), TypeError> {
        let st = self.check_expr(scrutinee, env, borrows, UseMode::Move)?;
        let Type::Named(ename) = &st else {
            return Err(TypeError::MatchNonEnum(st, span));
        };
        let Some(edef) = self.enums.get(ename).cloned() else {
            return Err(TypeError::MatchNonEnum(st, span));
        };

        let mut seen = HashSet::new();
        let mut result_ty: Option<Type> = None;
        let mut arm_result_tokens: Vec<BorrowTokenId> = Vec::new();
        let before = env.clone();
        let mut moved_union: HashMap<String, bool> = HashMap::new();

        for arm in arms.iter_mut() {
            *env = before.clone();
            let info = self
                .variants
                .get(&arm.variant)
                .ok_or_else(|| TypeError::UnknownVariant(arm.variant.clone(), arm.span))?;
            if info.enum_name != edef.name {
                return Err(TypeError::VariantWrongEnum(
                    arm.variant.clone(),
                    info.enum_name.clone(),
                    edef.name.clone(),
                    arm.span,
                ));
            }
            if !seen.insert(arm.variant.clone()) {
                return Err(TypeError::MatchDuplicateArm(arm.variant.clone(), arm.span));
            }

            match (&info.payload, &arm.binding) {
                (None, Some(_)) => {
                    return Err(TypeError::MatchUnitBinding(arm.variant.clone(), arm.span));
                }
                (Some(_), None) => {
                    return Err(TypeError::MatchMissingBinding(
                        arm.variant.clone(),
                        arm.span,
                    ));
                }
                _ => {}
            }

            let prev = if let (Some(pty), Some(bname)) = (&info.payload, &arm.binding) {
                if borrows.is_source_borrowed(bname) {
                    return Err(TypeError::BorrowShadowed(bname.clone(), arm.span));
                }
                let prev = env.insert(bname.clone(), Local::new(pty.clone()));
                Some((bname.clone(), prev))
            } else {
                None
            };

            let (bt, arm_info) =
                self.check_expr_prov(&mut arm.body, env, borrows, UseMode::Move)?;
            if let Some((bname, _)) = &prev
                && borrows
                    .sources_of(&arm_info.tokens)
                    .iter()
                    .any(|s| s == bname)
            {
                return Err(TypeError::RefOutlivesSource {
                    local: bname.clone(),
                    span: arm.body.span,
                });
            }
            for (name, local) in env.iter() {
                if !before.contains_key(name) {
                    continue;
                }
                if prev.as_ref().is_some_and(|(bname, _)| name == bname) {
                    continue;
                }
                if local.moved {
                    *moved_union.entry(name.clone()).or_insert(false) = true;
                }
            }
            if let Some((bname, prev)) = prev {
                let bound_tokens = env
                    .get(&bname)
                    .map(|l| l.borrow_tokens.clone())
                    .unwrap_or_default();
                borrows.release_all(&bound_tokens);
                match prev {
                    Some(t) => {
                        env.insert(bname, t);
                    }
                    None => {
                        env.remove(&bname);
                    }
                }
            }

            arm_result_tokens.extend(arm_info.tokens);

            match &result_ty {
                None => result_ty = Some(bt),
                Some(expected) => expect(expected, &bt, arm.body.span)?,
            }
        }

        *env = before;
        for (name, moved) in moved_union {
            if moved && let Some(local) = env.get_mut(&name) {
                local.moved = true;
            }
        }

        for v in &edef.variants {
            if !seen.contains(&v.name) {
                return Err(TypeError::MatchNonExhaustive(v.name.clone(), span));
            }
        }

        let ty = result_ty.unwrap_or(Type::Unit);
        let mut result_info = ExprInfo::default();
        if contains_ref(&ty) {
            borrows.merge_tokens(&mut result_info.tokens, &arm_result_tokens);
        } else {
            borrows.release_all(&arm_result_tokens);
        }

        Ok((ty, result_info))
    }

    /// Check that all args are the same numeric type; return that type.
    fn check_numeric_args(
        &mut self,
        op: &str,
        args: &mut [Expr],
        env: &mut Env,
        borrows: &mut BorrowCtx,
    ) -> Result<Type, TypeError> {
        let first_span = args[0].span;
        let first = self.check_expr(&mut args[0], env, borrows, UseMode::Move)?;
        if !is_numeric(&first) {
            return Err(TypeError::BadOperand {
                op: op.into(),
                ty: first,
                span: first_span,
            });
        }
        for arg in args.iter_mut().skip(1) {
            let s = arg.span;
            let t = self.check_expr(arg, env, borrows, UseMode::Move)?;
            expect(&first, &t, s)?;
        }
        Ok(first)
    }

    fn check_call(
        &mut self,
        callee: &mut String,
        args: &mut [Expr],
        env: &mut Env,
        borrows: &mut BorrowCtx,
        call_span: Span,
        result_tokens: &mut Vec<BorrowTokenId>,
    ) -> Result<Type, TypeError> {
        // Canonical call resolution order (mirrors Codegen::emit_call):
        // builtin -> struct constructor -> enum variant constructor ->
        // trait method -> generic function -> regular function.
        // Reserved-name validation prevents user definitions from shadowing
        // the earlier categories; trait calls are rewritten to mangled impl
        // function names here.
        if let Some(builtin) = builtins::lookup(callee.as_str()) {
            if !builtin.arity.accepts(args.len()) {
                return Err(TypeError::Arity {
                    name: callee.clone(),
                    expected: builtin.arity.expected(),
                    got: args.len(),
                    span: call_span,
                });
            }
            return self.check_builtin_call(callee, builtin, args, env, borrows, result_tokens);
        }

        // Struct constructor
        if self.structs.contains_key(callee.as_str()) {
            let sdef = self.structs[callee.as_str()].clone();
            if sdef.fields.len() != args.len() {
                return Err(TypeError::Arity {
                    name: callee.clone(),
                    expected: sdef.fields.len(),
                    got: args.len(),
                    span: call_span,
                });
            }
            let mut held = Vec::new();
            for (field, arg) in sdef.fields.iter().zip(args.iter_mut()) {
                let s = arg.span;
                let (at, ainfo) = self.check_expr_prov(arg, env, borrows, UseMode::Move)?;
                held.extend(ainfo.tokens);
                expect(&field.ty, &at, s)?;
            }
            borrows.release_all(&held);
            return Ok(Type::Named(sdef.name));
        }

        // Enum variant constructor
        if self.variants.contains_key(callee.as_str()) {
            let info = self.variants[callee.as_str()].clone();
            match &info.payload {
                None => {
                    if !args.is_empty() {
                        return Err(TypeError::Arity {
                            name: callee.clone(),
                            expected: 0,
                            got: args.len(),
                            span: call_span,
                        });
                    }
                }
                Some(pty) => {
                    if args.len() != 1 {
                        return Err(TypeError::Arity {
                            name: callee.clone(),
                            expected: 1,
                            got: args.len(),
                            span: call_span,
                        });
                    }
                    let s = args[0].span;
                    let (at, ainfo) =
                        self.check_expr_prov(&mut args[0], env, borrows, UseMode::Move)?;
                    expect(pty, &at, s)?;
                    borrows.release_all(&ainfo.tokens);
                }
            }
            return Ok(Type::Named(info.enum_name));
        }

        // Trait method: resolve impl by first arg type and rewrite callee to mangled name.
        if let Some(trait_name) = self.trait_methods.get(callee).cloned() {
            if args.is_empty() {
                return Err(TypeError::TraitCallNoReceiver(call_span));
            }
            let (recv_ty, recv_info) =
                self.check_expr_prov(&mut args[0], env, borrows, UseMode::Move)?;
            let mut held = recv_info.tokens;
            if !self.impls.contains(&(trait_name.clone(), recv_ty.clone())) {
                return Err(TypeError::MissingImpl {
                    trait_name,
                    ty: recv_ty,
                    span: call_span,
                });
            }
            let mangled = mangle_method(&trait_name, &recv_ty, callee);
            let sig = self
                .fns
                .get(&mangled)
                .cloned()
                .ok_or_else(|| TypeError::UndefinedFn(mangled.clone(), call_span))?;
            if sig.params.len() != args.len() {
                return Err(TypeError::Arity {
                    name: callee.clone(),
                    expected: sig.params.len(),
                    got: args.len(),
                    span: call_span,
                });
            }
            // Receiver already checked; remaining args against mangled sig.
            expect_arg(&sig.params[0], &recv_ty, args[0].span)?;
            for (param_ty, arg) in sig.params.iter().skip(1).zip(args.iter_mut().skip(1)) {
                let s = arg.span;
                let (at, ainfo) = self.check_expr_prov(arg, env, borrows, UseMode::Move)?;
                held.extend(ainfo.tokens);
                expect_arg(param_ty, &at, s)?;
            }
            borrows.release_all(&held);
            *callee = mangled;
            return Ok(sig.ret.clone());
        }

        if self.generic_fns.contains_key(callee.as_str()) {
            return self.check_generic_call(callee, args, env, borrows, call_span);
        }
        let sig = self
            .fns
            .get(callee.as_str())
            .cloned()
            .ok_or_else(|| TypeError::UndefinedFn(callee.clone(), call_span))?;
        if sig.params.len() != args.len() {
            return Err(TypeError::Arity {
                name: callee.clone(),
                expected: sig.params.len(),
                got: args.len(),
                span: call_span,
            });
        }
        let mut held = Vec::new();
        for (param_ty, arg) in sig.params.iter().zip(args.iter_mut()) {
            let s = arg.span;
            let (at, ainfo) = self.check_expr_prov(arg, env, borrows, UseMode::Move)?;
            held.extend(ainfo.tokens);
            expect_arg(param_ty, &at, s)?;
        }
        borrows.release_all(&held);
        Ok(sig.ret.clone())
    }

    fn check_builtin_call(
        &mut self,
        callee: &str,
        builtin: &Builtin,
        args: &mut [Expr],
        env: &mut Env,
        borrows: &mut BorrowCtx,
        result_tokens: &mut Vec<BorrowTokenId>,
    ) -> Result<Type, TypeError> {
        match builtin.operands {
            Operands::Numeric => self.check_numeric_args(callee, args, env, borrows),
            Operands::OrderedCmp | Operands::EqualityCmp => {
                let is_eq = matches!(builtin.operands, Operands::EqualityCmp);
                let a_span = args[0].span;
                let a = self.check_expr(&mut args[0], env, borrows, UseMode::Move)?;
                let allowed = if is_eq {
                    is_numeric(&a) || a == Type::Bool || a == Type::Str
                } else {
                    is_numeric(&a)
                };
                if !allowed {
                    return Err(TypeError::BadOperand {
                        op: callee.to_string(),
                        ty: a,
                        span: a_span,
                    });
                }
                let b_span = args[1].span;
                let b = self.check_expr(&mut args[1], env, borrows, UseMode::Move)?;
                if a != b {
                    return Err(TypeError::Mismatch {
                        expected: a,
                        found: b,
                        span: b_span,
                    });
                }
                Ok(Type::Bool)
            }
            Operands::Bool => {
                for a in args.iter_mut() {
                    let s = a.span;
                    let t = self.check_expr(a, env, borrows, UseMode::Move)?;
                    expect(&Type::Bool, &t, s)?;
                }
                Ok(Type::Bool)
            }
            Operands::UnaryBool => {
                let s = args[0].span;
                let t = self.check_expr(&mut args[0], env, borrows, UseMode::Move)?;
                expect(&Type::Bool, &t, s)?;
                Ok(Type::Bool)
            }
            Operands::Print => {
                let s = args[0].span;
                let t = self.check_expr(&mut args[0], env, borrows, UseMode::Move)?;
                match t {
                    Type::Str | Type::I32 | Type::I64 | Type::F32 | Type::F64 | Type::Bool => {
                        Ok(Type::Unit)
                    }
                    other => Err(TypeError::BadOperand {
                        op: callee.to_string(),
                        ty: other,
                        span: s,
                    }),
                }
            }
            Operands::ToStr => {
                let s = args[0].span;
                let t = self.check_expr(&mut args[0], env, borrows, UseMode::Move)?;
                match t {
                    Type::Str | Type::I32 | Type::I64 | Type::F32 | Type::F64 | Type::Bool => {
                        Ok(Type::Str)
                    }
                    other => Err(TypeError::BadOperand {
                        op: callee.to_string(),
                        ty: other,
                        span: s,
                    }),
                }
            }
            Operands::StrConcat => {
                for a in args.iter_mut() {
                    let s = a.span;
                    let t = self.check_expr(a, env, borrows, UseMode::Move)?;
                    expect(&Type::Str, &t, s)?;
                }
                Ok(Type::Str)
            }
            Operands::StrLen => {
                let s = args[0].span;
                let t = self.check_expr(&mut args[0], env, borrows, UseMode::Move)?;
                expect(&Type::Str, &t, s)?;
                Ok(Type::I32)
            }
            Operands::ArrayGet => {
                let a_span = args[0].span;
                let at = self.check_expr(&mut args[0], env, borrows, UseMode::Move)?;
                let Type::Array { elem, len } = at else {
                    return Err(TypeError::BadOperand {
                        op: callee.to_string(),
                        ty: at,
                        span: a_span,
                    });
                };
                let const_idx = const_int_lit(&args[1]);
                let i_span = args[1].span;
                let it = self.check_expr(&mut args[1], env, borrows, UseMode::Move)?;
                expect(&Type::I32, &it, i_span)?;
                if let Some(index) = const_idx
                    && (index < 0 || index >= i64::from(len))
                {
                    return Err(TypeError::ArrayIndexOutOfBounds {
                        index,
                        len,
                        span: i_span,
                    });
                }
                Ok(*elem)
            }
            Operands::ArraySet => {
                let a_span = args[0].span;
                let at = self.check_expr(&mut args[0], env, borrows, UseMode::Move)?;
                let Type::Array { elem, len } = at else {
                    return Err(TypeError::BadOperand {
                        op: callee.to_string(),
                        ty: at,
                        span: a_span,
                    });
                };
                let const_idx = const_int_lit(&args[1]);
                let i_span = args[1].span;
                let it = self.check_expr(&mut args[1], env, borrows, UseMode::Move)?;
                expect(&Type::I32, &it, i_span)?;
                if let Some(index) = const_idx
                    && (index < 0 || index >= i64::from(len))
                {
                    return Err(TypeError::ArrayIndexOutOfBounds {
                        index,
                        len,
                        span: i_span,
                    });
                }
                let v_span = args[2].span;
                let vt = self.check_expr(&mut args[2], env, borrows, UseMode::Move)?;
                expect(&elem, &vt, v_span)?;
                Ok(Type::Unit)
            }
            Operands::ArrayLen => {
                let a_span = args[0].span;
                let at = self.check_expr(&mut args[0], env, borrows, UseMode::Move)?;
                if !matches!(at, Type::Array { .. }) {
                    return Err(TypeError::BadOperand {
                        op: callee.to_string(),
                        ty: at,
                        span: a_span,
                    });
                }
                Ok(Type::I32)
            }
            Operands::Unbox => {
                let a_span = args[0].span;
                let at = self.check_expr(&mut args[0], env, borrows, UseMode::Move)?;
                let Type::Box(inner) = at else {
                    return Err(TypeError::BadOperand {
                        op: callee.to_string(),
                        ty: at,
                        span: a_span,
                    });
                };
                Ok(*inner)
            }
            Operands::VecPush => {
                let a_span = args[0].span;
                // Place receivers are mutated in place (Ref); rvalue
                // receivers are owned temporaries (Move), matching codegen's
                // `emit_place_arg` load-and-drop behavior.
                let receiver_root = root_local_name(&args[0]).map(str::to_string);
                let receiver_mode = if receiver_root.is_some() {
                    UseMode::Ref
                } else {
                    UseMode::Move
                };
                let at = self.check_expr(&mut args[0], env, borrows, receiver_mode)?;
                let Type::Vec { elem } = at else {
                    return Err(TypeError::BadOperand {
                        op: callee.to_string(),
                        ty: at,
                        span: a_span,
                    });
                };
                reject_mutate_while_borrowed(&args[0], borrows, a_span)?;
                // Codegen loads the receiver pointer before evaluating the
                // value argument; hold a shared borrow on the root local so
                // the value cannot mutate, move, or shadow the receiver.
                let guard = receiver_root.map(|root| borrows.fresh_token(root));
                let v_span = args[1].span;
                let vt_res = self.check_expr(&mut args[1], env, borrows, UseMode::Move);
                if let Some(id) = guard {
                    borrows.release(id);
                }
                let vt = vt_res?;
                expect(&elem, &vt, v_span)?;
                Ok(Type::Unit)
            }
            Operands::VecPop => {
                let a_span = args[0].span;
                let receiver_mode = if is_place_expr(&args[0]) {
                    UseMode::Ref
                } else {
                    UseMode::Move
                };
                let at = self.check_expr(&mut args[0], env, borrows, receiver_mode)?;
                let Type::Vec { elem } = at else {
                    return Err(TypeError::BadOperand {
                        op: callee.to_string(),
                        ty: at,
                        span: a_span,
                    });
                };
                reject_mutate_while_borrowed(&args[0], borrows, a_span)?;
                Ok(*elem)
            }
            Operands::VecGet => {
                let a_span = args[0].span;
                let receiver_root = root_local_name(&args[0]).map(str::to_string);
                let receiver_mode = if receiver_root.is_some() {
                    UseMode::Ref
                } else {
                    UseMode::Move
                };
                let at = self.check_expr(&mut args[0], env, borrows, receiver_mode)?;
                let Type::Vec { elem } = at else {
                    return Err(TypeError::BadOperand {
                        op: callee.to_string(),
                        ty: at,
                        span: a_span,
                    });
                };
                if is_move_type(&elem) {
                    return Err(TypeError::VecGetMoveElem((*elem).clone(), a_span));
                }
                // Codegen loads the receiver pointer before evaluating the
                // index; guard the root local against mutation/move/shadow
                // while the index is checked.
                let guard = receiver_root.map(|root| borrows.fresh_token(root));
                let i_span = args[1].span;
                let it_res = self.check_expr(&mut args[1], env, borrows, UseMode::Move);
                if let Some(id) = guard {
                    borrows.release(id);
                }
                let it = it_res?;
                expect(&Type::I32, &it, i_span)?;
                Ok(*elem)
            }
            Operands::VecGetRef => {
                let a_span = args[0].span;
                let receiver_mode = if is_place_expr(&args[0]) {
                    UseMode::Ref
                } else {
                    UseMode::Move
                };
                let at = self.check_expr(&mut args[0], env, borrows, receiver_mode)?;
                let Type::Vec { elem } = at else {
                    return Err(TypeError::BadOperand {
                        op: callee.to_string(),
                        ty: at,
                        span: a_span,
                    });
                };
                let ExprKind::Var(name) = &args[0].kind else {
                    return Err(TypeError::VecGetRefTemporary(a_span));
                };
                let source = name.clone();
                // Establish the borrow token before checking the index:
                // codegen loads the Vec pointer before evaluating the index,
                // so mutating/moving/shadowing the source there would
                // invalidate the pointer. The token is the result's borrow.
                let token = borrows.fresh_token(source);
                let i_span = args[1].span;
                let it_res = self.check_expr(&mut args[1], env, borrows, UseMode::Move);
                let it = match it_res {
                    Ok(it) => it,
                    Err(err) => {
                        borrows.release(token);
                        return Err(err);
                    }
                };
                if let Err(err) = expect(&Type::I32, &it, i_span) {
                    borrows.release(token);
                    return Err(err);
                }
                match *elem {
                    elem @ Type::Named(_) => {
                        result_tokens.push(token);
                        Ok(Type::Ref(Box::new(elem)))
                    }
                    other => {
                        borrows.release(token);
                        Err(TypeError::BadOperand {
                            op: callee.to_string(),
                            ty: other,
                            span: a_span,
                        })
                    }
                }
            }
            Operands::VecLen => {
                let a_span = args[0].span;
                let receiver_mode = if is_place_expr(&args[0]) {
                    UseMode::Ref
                } else {
                    UseMode::Move
                };
                let at = self.check_expr(&mut args[0], env, borrows, receiver_mode)?;
                if !matches!(at, Type::Vec { .. }) {
                    return Err(TypeError::BadOperand {
                        op: callee.to_string(),
                        ty: at,
                        span: a_span,
                    });
                }
                Ok(Type::I32)
            }
            Operands::RcNew => {
                let a_span = args[0].span;
                let at = self.check_expr(&mut args[0], env, borrows, UseMode::Move)?;
                if matches!(
                    at,
                    Type::Unit | Type::Array { .. } | Type::Ref(_) | Type::Weak(_)
                ) {
                    return Err(TypeError::BadOperand {
                        op: callee.to_string(),
                        ty: at,
                        span: a_span,
                    });
                }
                Ok(Type::Rc(Box::new(at)))
            }
            Operands::RcClone => {
                let a_span = args[0].span;
                let at = self.check_expr(&mut args[0], env, borrows, UseMode::Ref)?;
                let Type::Rc(_) = &at else {
                    return Err(TypeError::BadOperand {
                        op: callee.to_string(),
                        ty: at,
                        span: a_span,
                    });
                };
                Ok(at)
            }
            Operands::RcDowngrade => {
                let a_span = args[0].span;
                let at = self.check_expr(&mut args[0], env, borrows, UseMode::Ref)?;
                let Type::Rc(inner) = at else {
                    return Err(TypeError::BadOperand {
                        op: callee.to_string(),
                        ty: at,
                        span: a_span,
                    });
                };
                Ok(Type::Weak(inner))
            }
            Operands::RcUpgrade => {
                let a_span = args[0].span;
                let at = self.check_expr(&mut args[0], env, borrows, UseMode::Ref)?;
                let Type::Weak(inner) = at else {
                    return Err(TypeError::BadOperand {
                        op: callee.to_string(),
                        ty: at,
                        span: a_span,
                    });
                };
                // May be null at runtime; type is still `(Rc T)`.
                Ok(Type::Rc(inner))
            }
            Operands::RcIsNull => {
                let a_span = args[0].span;
                let at = self.check_expr(&mut args[0], env, borrows, UseMode::Ref)?;
                if !matches!(at, Type::Rc(_)) {
                    return Err(TypeError::BadOperand {
                        op: callee.to_string(),
                        ty: at,
                        span: a_span,
                    });
                }
                Ok(Type::Bool)
            }
            Operands::RcDeref => {
                let a_span = args[0].span;
                // Places are observed (not moved); temporaries are owned and
                // dropped by codegen after the payload is copied/retained.
                let arg_mode = if is_place_expr(&args[0]) {
                    UseMode::Ref
                } else {
                    UseMode::Move
                };
                let at = self.check_expr(&mut args[0], env, borrows, arg_mode)?;
                let Type::Rc(inner) = at else {
                    return Err(TypeError::BadOperand {
                        op: callee.to_string(),
                        ty: at,
                        span: a_span,
                    });
                };
                let inner_ty = *inner;
                match inner_ty {
                    Type::I32
                    | Type::I64
                    | Type::F32
                    | Type::F64
                    | Type::Bool
                    | Type::Str
                    | Type::Rc(_) => Ok(inner_ty),
                    Type::Named(_) => {
                        let ExprKind::Var(name) = &args[0].kind else {
                            return Err(TypeError::RcDerefTemporary(a_span));
                        };
                        let token = borrows.fresh_token(name.clone());
                        result_tokens.push(token);
                        Ok(Type::Ref(Box::new(inner_ty)))
                    }
                    Type::Box(_) | Type::Vec { .. } => {
                        Err(TypeError::RcDerefMovePayload(inner_ty, a_span))
                    }
                    _ => Err(TypeError::BadOperand {
                        op: callee.to_string(),
                        ty: Type::Rc(Box::new(inner_ty)),
                        span: a_span,
                    }),
                }
            }
            Operands::Borrow => {
                let s = args[0].span;
                let ExprKind::Var(name) = &args[0].kind else {
                    return Err(TypeError::BadOperand {
                        op: callee.to_string(),
                        ty: Type::Unit,
                        span: s,
                    });
                };
                let source = name.clone();
                let at = self.check_expr(&mut args[0], env, borrows, UseMode::Ref)?;
                match at {
                    Type::Named(_) => {
                        let token = borrows.fresh_token(source);
                        result_tokens.push(token);
                        Ok(Type::Ref(Box::new(at)))
                    }
                    other => Err(TypeError::BadOperand {
                        op: callee.to_string(),
                        ty: other,
                        span: s,
                    }),
                }
            }
        }
    }

    fn check_generic_call(
        &mut self,
        callee: &mut String,
        args: &mut [Expr],
        env: &mut Env,
        borrows: &mut BorrowCtx,
        call_span: Span,
    ) -> Result<Type, TypeError> {
        let g = self.generic_fns[callee.as_str()].clone();
        if g.params.len() != args.len() {
            return Err(TypeError::Arity {
                name: callee.clone(),
                expected: g.params.len(),
                got: args.len(),
                span: call_span,
            });
        }

        let tp_names: HashSet<String> = g.type_params.iter().map(|(n, _)| n.clone()).collect();
        let mut subst: HashMap<String, Type> = HashMap::new();
        let mut arg_tys = Vec::with_capacity(args.len());
        let mut held = Vec::new();
        for (param, arg) in g.params.iter().zip(args.iter_mut()) {
            let s = arg.span;
            let (at, ainfo) = self.check_expr_prov(arg, env, borrows, UseMode::Move)?;
            held.extend(ainfo.tokens);
            unify_type_param(&param.ty, &at, &tp_names, &mut subst, s)?;
            arg_tys.push(at);
        }

        let mut type_args = Vec::with_capacity(g.type_params.len());
        for (name, bound) in &g.type_params {
            let Some(ty) = subst.get(name).cloned() else {
                return Err(TypeError::InferTypeParam(name.clone(), call_span));
            };
            if contains_unit(&ty) {
                return Err(TypeError::InvalidUnitPosition {
                    what: "a generic type argument",
                    span: call_span,
                });
            }
            if let Some(trait_name) = bound
                && !self.impls.contains(&(trait_name.clone(), ty.clone()))
            {
                return Err(TypeError::MissingImpl {
                    trait_name: trait_name.clone(),
                    ty,
                    span: call_span,
                });
            }
            type_args.push(ty);
        }

        let mangled = self.instantiate_generic(&g, &type_args, &subst, call_span)?;
        let sig = self.fns[&mangled].clone();
        for (param_ty, (arg, at)) in sig.params.iter().zip(args.iter().zip(arg_tys.iter())) {
            expect_arg(param_ty, at, arg.span)?;
        }
        borrows.release_all(&held);
        *callee = mangled;
        Ok(sig.ret)
    }

    /// Clone a generic template with `subst`, type-check the body, and cache it.
    fn instantiate_generic(
        &mut self,
        g: &GenericFunction,
        type_args: &[Type],
        subst: &HashMap<String, Type>,
        call_span: Span,
    ) -> Result<String, TypeError> {
        for ty in type_args {
            if contains_unit(ty) {
                return Err(TypeError::InvalidUnitPosition {
                    what: "a generic type argument",
                    span: g.span,
                });
            }
        }
        let key = (g.name.clone(), type_args.to_vec());
        if let Some(mangled) = self.mono_cache.get(&key) {
            return Ok(mangled.clone());
        }

        // Reject new monomorphizations whose type arguments are too deeply
        // nested before mangling or checking the body. This bounds recursive
        // generics whose type arguments grow on each call.
        for ty in type_args {
            let depth = type_depth(ty);
            if depth > MAX_GENERIC_TYPE_DEPTH {
                return Err(TypeError::GenericInstantiationLimit {
                    name: g.name.clone(),
                    detail: format!(
                        "type argument {ty} has nesting depth {depth}, exceeding maximum {MAX_GENERIC_TYPE_DEPTH}"
                    ),
                    span: call_span,
                });
            }
        }
        if self.mono_cache.len() >= MAX_GENERIC_INSTANCES {
            return Err(TypeError::GenericInstantiationLimit {
                name: g.name.clone(),
                detail: format!(
                    "too many monomorphized generic instances (maximum {MAX_GENERIC_INSTANCES})"
                ),
                span: call_span,
            });
        }

        let mangled = mangle_mono(&g.name, type_args);
        let params: Vec<Param> = g
            .params
            .iter()
            .map(|p| Param {
                name: p.name.clone(),
                ty: subst_type(&p.ty, subst),
                span: p.span,
            })
            .collect();
        for p in &params {
            self.resolve_type(&p.ty, p.span)?;
            reject_unit_value_type(&p.ty, p.span, "a parameter type")?;
        }
        let ret = subst_type(&g.ret, subst);
        self.resolve_type(&ret, g.span)?;
        reject_ref_return(&ret, g.span)?;
        let mut body = g.body.clone();
        subst_expr(&mut body, subst);

        // Register signature before checking body (allows recursion / mutual calls).
        let sig = FnSig {
            params: params.iter().map(|p| p.ty.clone()).collect(),
            ret: ret.clone(),
        };
        self.fns.insert(mangled.clone(), sig);
        self.mono_cache.insert(key, mangled.clone());

        let mut env: Env = HashMap::new();
        for p in &params {
            env.insert(p.name.clone(), Local::new(p.ty.clone()));
        }
        let mut borrows = BorrowCtx::default();
        let body_span = body.span;
        let body_ty = self.check_expr(&mut body, &mut env, &mut borrows, UseMode::Move)?;
        expect(&ret, &body_ty, body_span)?;
        debug_assert!(
            borrows.tokens.is_empty(),
            "leaked borrow tokens: {borrows:?}"
        );

        self.mono_fns.push(Function {
            name: mangled.clone(),
            params,
            ret,
            body,
            span: g.span,
        });
        Ok(mangled)
    }
}

fn subst_type(ty: &Type, subst: &HashMap<String, Type>) -> Type {
    match ty {
        Type::Named(n) => subst.get(n).cloned().unwrap_or_else(|| ty.clone()),
        Type::Array { elem, len } => Type::Array {
            elem: Box::new(subst_type(elem, subst)),
            len: *len,
        },
        Type::Ref(inner) => Type::Ref(Box::new(subst_type(inner, subst))),
        Type::Box(inner) => Type::Box(Box::new(subst_type(inner, subst))),
        Type::Vec { elem } => Type::Vec {
            elem: Box::new(subst_type(elem, subst)),
        },
        Type::Rc(inner) => Type::Rc(Box::new(subst_type(inner, subst))),
        Type::Weak(inner) => Type::Weak(Box::new(subst_type(inner, subst))),
        other => other.clone(),
    }
}

fn subst_expr(e: &mut Expr, subst: &HashMap<String, Type>) {
    match &mut e.kind {
        ExprKind::Lit(_) | ExprKind::Var(_) | ExprKind::Break => {}
        ExprKind::If {
            cond,
            then_branch,
            else_branch,
        } => {
            subst_expr(cond, subst);
            subst_expr(then_branch, subst);
            subst_expr(else_branch, subst);
        }
        ExprKind::Let { bindings, body } => {
            for b in bindings.iter_mut() {
                b.ty = subst_type(&b.ty, subst);
                subst_expr(&mut b.value, subst);
            }
            subst_expr(body, subst);
        }
        ExprKind::Do(es) => {
            for ex in es.iter_mut() {
                subst_expr(ex, subst);
            }
        }
        ExprKind::Cast { ty, expr } => {
            *ty = subst_type(ty, subst);
            subst_expr(expr, subst);
        }
        ExprKind::Set { value, .. } => subst_expr(value, subst),
        ExprKind::SetField { base, value, .. } => {
            subst_expr(base, subst);
            subst_expr(value, subst);
        }
        ExprKind::While { cond, body } => {
            subst_expr(cond, subst);
            subst_expr(body, subst);
        }
        ExprKind::Loop { body } => subst_expr(body, subst),
        ExprKind::ArrayLit { elem_ty, elems } => {
            *elem_ty = subst_type(elem_ty, subst);
            for el in elems.iter_mut() {
                subst_expr(el, subst);
            }
        }
        ExprKind::BoxOf { expr } => subst_expr(expr, subst),
        ExprKind::VecNew { elem_ty } => {
            *elem_ty = subst_type(elem_ty, subst);
        }
        ExprKind::Field { base, .. } => subst_expr(base, subst),
        ExprKind::Match { scrutinee, arms } => {
            subst_expr(scrutinee, subst);
            for arm in arms.iter_mut() {
                subst_expr(&mut arm.body, subst);
            }
        }
        ExprKind::Call { args, .. } => {
            for a in args.iter_mut() {
                subst_expr(a, subst);
            }
        }
    }
    e.ty = None;
}

/// Unify a (possibly generic) parameter type against a concrete argument type.
fn unify_type_param(
    pattern: &Type,
    concrete: &Type,
    type_params: &HashSet<String>,
    subst: &mut HashMap<String, Type>,
    span: Span,
) -> Result<(), TypeError> {
    match pattern {
        Type::Named(n) if type_params.contains(n) => {
            if let Some(prev) = subst.get(n) {
                expect(prev, concrete, span)
            } else {
                subst.insert(n.clone(), concrete.clone());
                Ok(())
            }
        }
        Type::Array {
            elem: pe,
            len: plen,
        } => match concrete {
            Type::Array {
                elem: ce,
                len: clen,
            } if plen == clen => unify_type_param(pe, ce, type_params, subst, span),
            _ => Err(TypeError::Mismatch {
                expected: pattern.clone(),
                found: concrete.clone(),
                span,
            }),
        },
        Type::Ref(pe) => match concrete {
            Type::Ref(ce) => unify_type_param(pe, ce, type_params, subst, span),
            _ => Err(TypeError::Mismatch {
                expected: pattern.clone(),
                found: concrete.clone(),
                span,
            }),
        },
        Type::Box(pe) => match concrete {
            Type::Box(ce) => unify_type_param(pe, ce, type_params, subst, span),
            _ => Err(TypeError::Mismatch {
                expected: pattern.clone(),
                found: concrete.clone(),
                span,
            }),
        },
        Type::Vec { elem: pe } => match concrete {
            Type::Vec { elem: ce } => unify_type_param(pe, ce, type_params, subst, span),
            _ => Err(TypeError::Mismatch {
                expected: pattern.clone(),
                found: concrete.clone(),
                span,
            }),
        },
        Type::Rc(pe) => match concrete {
            Type::Rc(ce) => unify_type_param(pe, ce, type_params, subst, span),
            _ => Err(TypeError::Mismatch {
                expected: pattern.clone(),
                found: concrete.clone(),
                span,
            }),
        },
        Type::Weak(pe) => match concrete {
            Type::Weak(ce) => unify_type_param(pe, ce, type_params, subst, span),
            _ => Err(TypeError::Mismatch {
                expected: pattern.clone(),
                found: concrete.clone(),
                span,
            }),
        },
        _ => expect_arg(pattern, concrete, span),
    }
}

fn lit_type(l: &Lit) -> Type {
    match l {
        Lit::Int(_, kind) => match kind {
            Some(IntKind::I32) => Type::I32,
            Some(IntKind::I64) => Type::I64,
            None => Type::I32, // default
        },
        Lit::Float(_, kind) => match kind {
            Some(FloatKind::F32) => Type::F32,
            Some(FloatKind::F64) => Type::F64,
            None => Type::F64, // default
        },
        Lit::Bool(_) => Type::Bool,
        Lit::Str(_) => Type::Str,
    }
}

fn const_int_lit(expr: &Expr) -> Option<i64> {
    match &expr.kind {
        ExprKind::Lit(Lit::Int(v, _)) => Some(*v),
        _ => None,
    }
}

fn is_numeric(t: &Type) -> bool {
    matches!(t, Type::I32 | Type::I64 | Type::F32 | Type::F64)
}

fn cast_allowed(from: &Type, to: &Type) -> bool {
    is_numeric(from) && is_numeric(to)
}

fn expect(expected: &Type, found: &Type, span: Span) -> Result<(), TypeError> {
    if expected == found {
        Ok(())
    } else {
        Err(TypeError::Mismatch {
            expected: expected.clone(),
            found: found.clone(),
            span,
        })
    }
}

/// Root local of a place expression (`Var` or a `Field` chain rooted at one).
fn root_local_name(place: &Expr) -> Option<&str> {
    match &place.kind {
        ExprKind::Var(name) => Some(name.as_str()),
        ExprKind::Field { base, .. } => root_local_name(base),
        _ => None,
    }
}

/// True when `expr` is a place expression codegen can address directly (a
/// local `Var` or a `Field` chain rooted at one).
fn is_place_expr(expr: &Expr) -> bool {
    root_local_name(expr).is_some()
}

/// Reject mutating a Vec (push/pop can reallocate or shrink) while its root
/// local is borrowed by a live `Ref`/`vget-ref` token.
fn reject_mutate_while_borrowed(
    place: &Expr,
    borrows: &BorrowCtx,
    span: Span,
) -> Result<(), TypeError> {
    if let Some(root) = root_local_name(place)
        && borrows.is_source_borrowed(root)
    {
        return Err(TypeError::MutateWhileBorrowed(root.to_string(), span));
    }
    Ok(())
}

/// Conservatively mark the root local of a place expression as moved after a
/// move-type field is taken out of it. Rejects the move if that local is
/// currently borrowed.
fn mark_place_base_moved(
    place: &Expr,
    env: &mut Env,
    borrows: &BorrowCtx,
    span: Span,
) -> Result<(), TypeError> {
    match &place.kind {
        ExprKind::Var(name) => {
            if let Some(local) = env.get_mut(name) {
                if borrows.is_source_borrowed(name) {
                    return Err(TypeError::MoveWhileBorrowed(name.clone(), span));
                }
                local.moved = true;
            }
            Ok(())
        }
        ExprKind::Field { base, .. } => mark_place_base_moved(base, env, borrows, span),
        _ => Ok(()),
    }
}

/// Snapshot each local's moved state in a deterministic order so loop checks
/// can detect locals moved while checking a loop condition/body.
fn snapshot_moved(env: &Env) -> Vec<(String, bool)> {
    let mut snapshot: Vec<(String, bool)> = env
        .iter()
        .map(|(name, local)| (name.clone(), local.moved))
        .collect();
    snapshot.sort_by(|a, b| a.0.cmp(&b.0));
    snapshot
}

/// Reject moving a local that existed before entering a loop: the loop may run
/// another iteration and reuse the local after it was moved.
fn reject_loop_carried_moves(
    snapshot: &[(String, bool)],
    env: &Env,
    span: Span,
) -> Result<(), TypeError> {
    for (name, was_moved) in snapshot {
        if !*was_moved && env.get(name).is_some_and(|local| local.moved) {
            return Err(TypeError::UseAfterMove(name.clone(), span));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser;

    fn check_src(src: &str) -> Result<(), TypeError> {
        let mut prog = parser::parse(src).expect("parse");
        TypeCk::new().check(&mut prog)
    }

    #[test]
    fn to_str_accepts_printable_types_and_rejects_others() {
        let ok = r#"
(defn main [] -> i32
  (let [a: str (to-str 1)
        b: str (to-str 5000000000i64)
        c: str (to-str 1.5)
        d: str (to-str 1.5f32)
        e: str (to-str true)
        f: str (to-str "s")]
    0))
"#;
        assert!(
            check_src(ok).is_ok(),
            "to-str should accept printable types"
        );

        let wrong_binding = r#"(defn main [] -> i32 (let [s: i32 (to-str 1)] 0))"#;
        match check_src(wrong_binding).expect_err("to-str result is str") {
            TypeError::Mismatch {
                expected,
                found,
                span,
            } => {
                assert_eq!(expected, Type::I32);
                assert_eq!(found, Type::Str);
                assert!(span.end > span.start);
            }
            other => panic!("expected Mismatch, got {other:?}"),
        }

        for (label, src, displayed) in [
            (
                "named",
                r#"
(struct Point [x: i32, y: i32])
(defn main [] -> i32 (println (to-str (Point 1 2))))
"#,
                "Point",
            ),
            (
                "array",
                r#"(defn main [] -> i32 (println (to-str (array i32 1 2))))"#,
                "(Array i32 2)",
            ),
        ] {
            match check_src(src).expect_err(label) {
                TypeError::BadOperand { op, ty, span } => {
                    assert_eq!(op, "to-str", "{label}");
                    assert_eq!(ty.to_string(), displayed, "{label}");
                    assert!(span.end > span.start, "{label}: empty error span");
                }
                other => panic!("{label}: expected BadOperand, got {other:?}"),
            }
        }

        let generic_ok = r#"
(defn f [T] [x: T] -> str (to-str x))
(defn main [] -> i32 (let [s: str (f 42)] (str-len s)))
"#;
        assert!(
            check_src(generic_ok).is_ok(),
            "generic to-str should instantiate with a printable type"
        );

        let generic_bad = r#"
(struct Point [x: i32, y: i32])
(defn f [T] [x: T] -> str (to-str x))
(defn main [] -> i32 (let [s: str (f (Point 1 2))] (str-len s)))
"#;
        assert!(
            matches!(
                check_src(generic_bad).expect_err("generic to-str on Point"),
                TypeError::BadOperand { ref op, .. } if op == "to-str"
            ),
            "generic to-str should reject Point at instantiation"
        );
    }

    #[test]
    fn vec_elements_allow_scalars_and_str() {
        for (ty, ctor) in [
            ("i32", "i32"),
            ("i64", "i64"),
            ("f32", "f32"),
            ("f64", "f64"),
            ("bool", "bool"),
            ("str", "str"),
        ] {
            let src = format!("(defn main [] -> i32 (let [v: (Vec {ty}) (vec {ctor})] 0))");
            assert!(
                check_src(&src).is_ok(),
                "type {ty} should be allowed: {src}"
            );
        }
        let src = r#"
(struct Holder [items: (Vec str)])
(enum MaybeNames None Names (Vec str))
(defn main [] -> i32
  (let [h: Holder (Holder (vec str))
        m: MaybeNames (Names (vec str))]
    0))
"#;
        assert!(check_src(src).is_ok());
    }

    #[test]
    fn vec_elements_allow_move_nested_and_reject_invalid_types() {
        for (label, ty) in [
            ("box", "(Box i32)"),
            ("box-point", "(Box Point)"),
            ("named", "Point"),
            ("vec", "(Vec i32)"),
            ("vec-point", "(Vec Point)"),
        ] {
            let src = format!(
                r#"
(struct Point [x: i32, y: i32])
(defn main [] -> i32
  (let [v: (Vec {ty}) (vec {ty})]
    0))
"#
            );
            assert!(
                check_src(&src).is_ok(),
                "{label}: Vec element {ty} should be allowed: {src}"
            );
        }

        let cases = [
            ("ref", "(Ref Point)"),
            ("array", "(Array i32 2)"),
            ("unit", "unit"),
            ("box-unit", "(Box unit)"),
            ("box-array", "(Box (Array i32 2))"),
            ("box-ref", "(Box (Ref Point))"),
            ("box-weak", "(Box (Weak i32))"),
            ("vec-unit", "(Vec unit)"),
        ];
        for (label, ty) in cases {
            let src = format!(
                r#"
(struct Point [x: i32, y: i32])
(defn main [] -> i32
  (let [v: (Vec {ty}) (vec {ty})]
    0))
"#
            );
            let err = check_src(&src).expect_err(label);
            assert!(
                matches!(err, TypeError::BadOperand { ref op, .. } if op == "Vec" || op == "vec"),
                "{label}: unexpected error {err:?}"
            );
        }

        let ctor = r#"
(defn main [] -> i32
  (let [v: (Vec i32) (vec (Box unit))]
    0))
"#;
        match check_src(ctor).expect_err("invalid vec constructor elem") {
            TypeError::BadOperand { op, .. } => assert_eq!(op, "vec"),
            other => panic!("expected BadOperand, got {other:?}"),
        }

        let generic = r#"
(defn f [T] [v: (Vec T)] -> i32 0)
(defn main [] -> i32 0)
"#;
        let err = check_src(generic).expect_err("generic Vec T");
        assert!(
            matches!(err, TypeError::BadOperand { .. }),
            "unexpected error {err:?}"
        );

        let generic_box = r#"
(defn f [T] [v: (Vec (Box T))] -> i32 0)
(defn main [] -> i32 0)
"#;
        let err = check_src(generic_box).expect_err("generic Vec Box T");
        assert!(
            matches!(err, TypeError::BadOperand { .. }),
            "unexpected error {err:?}"
        );

        let adt = r#"
(struct Point [x: i32])
(struct WithVec [items: (Vec Point)])
(struct WithBoxVec [items: (Vec (Box i32))])
(struct Node [value: i32, children: (Vec Node)])
(enum Maybe None Items (Vec Point))
(defn main [] -> i32 0)
"#;
        assert!(
            check_src(adt).is_ok(),
            "Vec Named/Box/recursive Named should be allowed in ADT fields"
        );

        let field = r#"
(struct Bad [items: (Vec unit)])
(defn main [] -> i32 0)
"#;
        assert!(
            matches!(
                check_src(field).expect_err("struct field Vec unit"),
                TypeError::BadAdtField(_, _)
            ),
            "struct field should reject Vec unit via BadAdtField"
        );

        let constructor_vec = r#"
(defn main [] -> i32
  (let [v: (Vec Point) (vec Point)]
    0))
"#;
        assert!(
            check_src(constructor_vec).is_err(),
            "undefined Point should still be rejected"
        );
    }

    #[test]
    fn vec_rc_weak_elements_allow_payload_safe_inners() {
        for ty in [
            "(Rc i32)",
            "(Weak i32)",
            "(Rc Point)",
            "(Weak Point)",
            "(Rc (Box Point))",
            "(Rc (Rc Point))",
            "(Rc (Vec Point))",
            "(Weak (Vec i32))",
            "(Weak (Vec Point))",
            "(Box (Vec i32))",
        ] {
            let src = format!(
                r#"
(struct Point [x: i32, y: i32])
(defn main [] -> i32
  (let [v: (Vec {ty}) (vec {ty})]
    0))
"#
            );
            assert!(
                check_src(&src).is_ok(),
                "type {ty} should be allowed: {src}"
            );
        }

        let adt_and_generic = r#"
(struct Point [x: i32])
(struct Holder [items: (Vec (Rc Point))])
(enum Maybe None Items (Vec (Weak i32)))
(defn identity [T] [x: T] -> T x)
(defn main [] -> i32
  (let [h: Holder (Holder (vec (Rc Point)))
        m: Maybe (Items (vec (Weak i32)))
        v: (Vec (Rc i64)) (vec (Rc i64))
        same: (Vec (Rc i64)) (identity v)]
    0))
"#;
        assert!(
            check_src(adt_and_generic).is_ok(),
            "ADT fields and generic concrete Vec Rc should be allowed"
        );
    }

    #[test]
    fn vec_rc_weak_elements_reject_invalid_inners() {
        let cases = [
            ("rc-unit", "(Rc unit)", "(Rc unit)"),
            ("rc-array", "(Rc (Array i32 2))", "(Rc (Array i32 2))"),
            ("rc-ref", "(Rc (Ref Point))", "(Rc &Point)"),
            ("rc-weak", "(Rc (Weak i32))", "(Rc (Weak i32))"),
            ("weak-weak", "(Weak (Weak i32))", "(Weak (Weak i32))"),
            ("weak-rc-unit", "(Weak (Rc unit))", "(Weak (Rc unit))"),
            (
                "rc-box-weak",
                "(Rc (Box (Weak i32)))",
                "(Rc (Box (Weak i32)))",
            ),
            (
                "rc-vec-weak",
                "(Rc (Vec (Weak (Weak i32))))",
                "(Rc (Vec (Weak (Weak i32))))",
            ),
        ];
        for (label, ty, displayed) in cases {
            let src = format!(
                r#"
(struct Point [x: i32, y: i32])
(defn main [] -> i32
  (let [v: (Vec {ty}) (vec {ty})]
    0))
"#
            );
            let err = check_src(&src).expect_err(label);
            match err {
                TypeError::BadOperand { op, ty: bad, span } => {
                    assert_eq!(op, "Vec", "{label}");
                    assert_eq!(bad.to_string(), displayed, "{label}");
                    assert!(span.end > span.start, "{label}: empty error span");
                }
                other => panic!("{label}: expected BadOperand, got {other:?}"),
            }
        }

        let field = r#"
(struct Point [x: i32])
(struct Bad [items: (Vec (Rc unit))])
(defn main [] -> i32 0)
"#;
        match check_src(field).expect_err("struct field Vec Rc unit") {
            TypeError::BadAdtField(ty, span) => {
                assert_eq!(ty.to_string(), "(Vec (Rc unit))");
                assert!(span.end > span.start);
            }
            other => panic!("expected BadAdtField, got {other:?}"),
        }

        let payload = r#"
(enum Bad None Items (Vec (Weak (Weak i32))))
(defn main [] -> i32 0)
"#;
        assert!(
            matches!(
                check_src(payload).expect_err("enum payload Vec Weak Weak"),
                TypeError::BadAdtField(_, _)
            ),
            "enum payload should reject nested Weak Vec element via BadAdtField"
        );

        let ctor = r#"
(defn main [] -> i32
  (let [v: (Vec i32) (vec (Rc unit))]
    0))
"#;
        assert!(
            matches!(
                check_src(ctor).expect_err("VecNew invalid Rc inner"),
                TypeError::BadOperand { ref op, .. } if op == "Vec" || op == "vec"
            ),
            "VecNew should reject invalid Rc inner via BadOperand"
        );
    }

    #[test]
    fn vget_rejects_move_elements() {
        let cases = [
            (
                "named",
                r#"
(struct Point [x: i32])
(defn main [] -> i32
  (let [v: (Vec Point) (vec Point)]
    (do
      (vpush! v (Point 1))
      (vget v 0))))
"#,
                "Point",
            ),
            (
                "box",
                r#"
(defn main [] -> i32
  (let [v: (Vec (Box i32)) (vec (Box i32))]
    (do
      (vpush! v (box 1))
      (vget v 0))))
"#,
                "(Box i32)",
            ),
            (
                "vec",
                r#"
(defn main [] -> i32
  (let [v: (Vec (Vec i32)) (vec (Vec i32))]
    (do
      (vpush! v (vec i32))
      (vget v 0))))
"#,
                "(Vec i32)",
            ),
        ];
        for (label, src, displayed) in cases {
            match check_src(src).expect_err(label) {
                TypeError::VecGetMoveElem(ty, span) => {
                    assert_eq!(ty.to_string(), displayed, "{label}");
                    assert!(span.end > span.start, "{label}: empty span");
                }
                other => panic!("{label}: expected VecGetMoveElem, got {other:?}"),
            }
        }
    }

    #[test]
    fn vpop_and_vget_ref_typecheck() {
        let ok_cases = [
            r#"
(defn main [] -> i32
  (let [v: (Vec i32) (vec i32)]
    (do
      (vpush! v 7)
      (vpop! v))))
"#,
            r#"
(struct Point [x: i32, y: i32])
(defn main [] -> i32
  (let [v: (Vec Point) (vec Point)]
    (do
      (vpush! v (Point 1 2))
      (let [r1: (Ref Point) (vget-ref v 0)
            r2: (Ref Point) (vget-ref v 0)]
        (do
          (vlen v)
          (+ (field r1 x) (field r2 y)))))))
"#,
            r#"
(struct Point [x: i32, y: i32])
(defn main [] -> i32
  (let [v: (Vec Point) (vec Point)]
    (do
      (vpush! v (Point 1 2))
      (vpush! v (Point (field (vget-ref v 0) x) 3))
      (vlen v))))
"#,
            r#"
(struct Node [value: i32, children: (Vec Node)])
(defn main [] -> i32
  (let [n: Node (Node 1 (vec Node))
        c: Node (Node 2 (vec Node))]
    (do
      (vpush! (field n children) c)
      (let [p: Node (vpop! (field n children))]
        (field p value)))))
"#,
            r#"
(struct Point [x: i32])
(defn id [T] [x: T] -> T x)
(defn main [] -> i32
  (let [v: (Vec Point) (vec Point)]
    (let [w: (Vec Point) (id v)]
      (vlen w))))
"#,
        ];
        for src in ok_cases {
            assert!(check_src(src).is_ok(), "src should typecheck: {src}");
        }

        let non_named = r#"
(defn main [] -> i32
  (let [v: (Vec i32) (vec i32)]
    (vget-ref v 0)))
"#;
        match check_src(non_named).expect_err("vget-ref non-Named") {
            TypeError::BadOperand { op, ty, .. } => {
                assert_eq!(op, "vget-ref");
                assert_eq!(ty.to_string(), "i32");
            }
            other => panic!("expected BadOperand, got {other:?}"),
        }

        let temp = r#"
(struct Point [x: i32])
(defn main [] -> i32
  (let [v: (Vec Point) (vec Point)]
    (vget-ref (vec Point) 0)))
"#;
        assert!(
            matches!(
                check_src(temp).expect_err("vget-ref temporary"),
                TypeError::VecGetRefTemporary(_)
            ),
            "temporary Vec should be rejected"
        );

        let moved = r#"
(struct Point [x: i32])
(defn main [] -> i32
  (let [v: (Vec Point) (vec Point)
        t: (Vec Point) v]
    (let [r: (Ref Point) (vget-ref v 0)]
      (field r x))))
"#;
        assert!(
            matches!(
                check_src(moved).expect_err("vget-ref moved Vec"),
                TypeError::UseAfterMove(_, _)
            ),
            "moved Vec should be rejected"
        );

        let escape = r#"
(struct Point [x: i32])
(defn main [] -> i32
  (let [r: (Ref Point)
        (let [v: (Vec Point) (vec Point)]
          (vget-ref v 0))]
    (field r x)))
"#;
        match check_src(escape).expect_err("vget-ref escape") {
            TypeError::RefOutlivesSource { local, .. } => assert_eq!(local, "v"),
            other => panic!("expected RefOutlivesSource, got {other:?}"),
        }

        let move_while_borrowed = r#"
(struct Point [x: i32])
(defn take [v: (Vec Point)] -> i32
  (vlen v))
(defn main [] -> i32
  (let [v: (Vec Point) (vec Point)]
    (let [r: (Ref Point) (vget-ref v 0)]
      (do
        (take v)
        (field r x)))))
"#;
        assert!(
            matches!(
                check_src(move_while_borrowed).expect_err("move borrowed Vec"),
                TypeError::MoveWhileBorrowed(_, _)
            ),
            "moving Vec while vget-ref is live should be rejected"
        );

        let set_while_borrowed = r#"
(struct Point [x: i32])
(defn main [] -> i32
  (let [v: (Vec Point) (vec Point)]
    (let [r: (Ref Point) (vget-ref v 0)]
      (do
        (set! v (vec Point))
        (field r x)))))
"#;
        assert!(
            matches!(
                check_src(set_while_borrowed).expect_err("assign borrowed Vec"),
                TypeError::AssignWhileBorrowed(_, _)
            ),
            "assigning Vec while vget-ref is live should be rejected"
        );

        let shadow_while_borrowed = r#"
(struct Point [x: i32])
(defn main [] -> i32
  (let [v: (Vec Point) (vec Point)]
    (let [r: (Ref Point) (vget-ref v 0)]
      (let [v: (Vec Point) (vec Point)]
        (field r x)))))
"#;
        assert!(
            matches!(
                check_src(shadow_while_borrowed).expect_err("shadow borrowed Vec"),
                TypeError::BorrowShadowed(_, _)
            ),
            "shadowing Vec while vget-ref is live should be rejected"
        );

        for (label, src) in [
            (
                "vpush",
                r#"
(struct Point [x: i32])
(defn main [] -> i32
  (let [v: (Vec Point) (vec Point)]
    (let [r: (Ref Point) (vget-ref v 0)]
      (do
        (vpush! v (Point 3 4))
        (field r x)))))
"#,
            ),
            (
                "vpop",
                r#"
(struct Point [x: i32])
(defn main [] -> i32
  (let [v: (Vec Point) (vec Point)]
    (let [r: (Ref Point) (vget-ref v 0)]
      (do
        (vpop! v)
        (field r x)))))
"#,
            ),
        ] {
            match check_src(src).expect_err(label) {
                TypeError::MutateWhileBorrowed(name, span) => {
                    assert_eq!(name, "v", "{label}");
                    assert!(span.end > span.start, "{label}: empty span");
                }
                other => panic!("{label}: expected MutateWhileBorrowed, got {other:?}"),
            }
        }

        let field_root = r#"
(struct Holder [v: (Vec i32)])
(defn main [] -> i32
  (let [h: Holder (Holder (vec i32))]
    (let [r: (Ref Holder) (borrow h)]
      (do
        (vpush! (field h v) 1)
        (vlen (field h v))))))
"#;
        match check_src(field_root).expect_err("mutate field of borrowed root") {
            TypeError::MutateWhileBorrowed(name, _) => assert_eq!(name, "h"),
            other => panic!("expected MutateWhileBorrowed, got {other:?}"),
        }
    }

    #[test]
    fn arrays_are_allowed_in_function_trait_and_generic_signatures() {
        let src = r#"
(trait Bump
  (bump [self, a: (Array i32 3)] -> (Array i32 3)))

(impl Bump for i32
  (bump [self, a: (Array i32 3)] -> (Array i32 3)
    (do
      (aset! a 0 (+ (aget a 0) self))
      a)))

(defn sum3 [a: (Array i32 3)] -> i32
  (+ (aget a 0) (+ (aget a 1) (aget a 2))))

(defn copy3 [a: (Array i32 3)] -> (Array i32 3)
  a)

(defn first2 [T] [a: (Array T 2)] -> T
  (aget a 0))

(defn id [T] [x: T] -> T x)

(defn main [] -> i32
  (let [a: (Array i32 3) (array i32 1 2 3)
        b: (Array i32 3) (copy3 a)
        c: (Array i32 3) (bump 1 a)
        d: i64 (first2 (array i64 7i64 8i64))
        e: (Array i32 2) (id (array i32 4 5))]
    (do
      (aset! a 0 9)
      (if (and (= d 7i64)
               (and (= (aget b 0) 1)
                    (and (= (aget c 0) 2)
                         (and (= (aget e 0) 4) (= (sum3 a) 14)))))
        0
        1))))
"#;
        assert!(check_src(src).is_ok());
    }

    #[test]
    fn extern_array_signatures_are_rejected() {
        let param = r#"
(extern "C" bad [a: (Array i32 3)] -> i32)
(defn main [] -> i32 0)
"#;
        match check_src(param).expect_err("extern array param") {
            TypeError::BadExternType(ty, _) => assert_eq!(ty.to_string(), "(Array i32 3)"),
            other => panic!("expected BadExternType, got {other:?}"),
        }

        let ret = r#"
(extern "C" bad [] -> (Array i32 3))
(defn main [] -> i32 0)
"#;
        match check_src(ret).expect_err("extern array ret") {
            TypeError::BadExternType(ty, _) => assert_eq!(ty.to_string(), "(Array i32 3)"),
            other => panic!("expected BadExternType, got {other:?}"),
        }
    }

    #[test]
    fn array_signature_errors_cover_elements_lengths_and_wrappers() {
        let bad_elem = r#"
(defn f [a: (Array str 2)] -> i32 0)
(defn main [] -> i32 0)
"#;
        assert!(matches!(
            check_src(bad_elem).expect_err("bad array elem"),
            TypeError::BadArrayElem(Type::Str, _)
        ));

        let mismatch = r#"
(defn take [a: (Array i32 3)] -> i32 0)
(defn main [] -> i32 (take (array i32 1 2)))
"#;
        match check_src(mismatch).expect_err("length mismatch") {
            TypeError::Mismatch {
                expected, found, ..
            } => {
                assert_eq!(expected.to_string(), "(Array i32 3)");
                assert_eq!(found.to_string(), "(Array i32 2)");
            }
            other => panic!("expected Mismatch, got {other:?}"),
        }

        for (ty, expected_op) in [
            ("(Box (Array i32 2))", "Box"),
            ("(Rc (Array i32 2))", "Rc"),
            ("(Weak (Array i32 2))", "Weak"),
            ("(Vec (Array i32 2))", "Vec"),
        ] {
            let src = format!("(defn f [a: {ty}] -> i32 0)\n(defn main [] -> i32 0)\n");
            match check_src(&src).expect_err("wrapped array should be rejected") {
                TypeError::BadOperand { op, .. } => assert_eq!(op, expected_op, "{ty}"),
                other => panic!("{ty}: expected BadOperand, got {other:?}"),
            }
        }

        assert!(matches!(
            check_src("(defn main [] -> (Array i32 2) (array i32 1 2))")
                .expect_err("main array return"),
            TypeError::InvalidMainSignature { .. }
        ));
    }

    #[test]
    fn str_and_bool_equality_are_allowed_but_ordering_is_not() {
        for op in ["=", "!="] {
            for args in [r#""a" "b""#, "true false"] {
                let src = format!(r#"(defn main [] -> i32 (if ({op} {args}) 0 1))"#);
                assert!(
                    check_src(&src).is_ok(),
                    "op {op} on {args} should be allowed"
                );
            }
        }
        for op in ["<", "<=", ">", ">="] {
            for args in [r#""a" "b""#, "true false"] {
                let src = format!(r#"(defn main [] -> i32 (if ({op} {args}) 0 1))"#);
                let err = check_src(&src).expect_err("ordering on str/bool should be rejected");
                match err {
                    TypeError::BadOperand { op: got, ty, span } => {
                        assert_eq!(got, op);
                        assert!(matches!(ty, Type::Bool | Type::Str), "ty={ty:?}");
                        assert!(span.end > span.start, "op {op}: empty error span");
                    }
                    other => panic!("op {op} on {args}: expected BadOperand, got {other:?}"),
                }
            }
        }
    }

    #[test]
    fn equality_rejects_unsupported_first_operand_before_second_move() {
        let src = r#"
(struct Point [x: i32])
(defn main [] -> i32
  (let [p: Point (Point 1)]
    (if (= p p) 0 1)))
"#;
        match check_src(src).expect_err("Named equality should be rejected") {
            TypeError::BadOperand { op, ty, span } => {
                assert_eq!(op, "=");
                assert_eq!(ty, Type::Named("Point".into()));
                assert!(span.end > span.start);
            }
            other => panic!("expected BadOperand, got {other:?}"),
        }
    }

    #[test]
    fn constant_array_indices_are_checked_at_compile_time() {
        let cases: &[(&str, i64)] = &[
            (
                r#"(defn main [] -> i32
  (let [a: (Array i32 3) (array i32 1 2 3)]
    (aget a -1)))"#,
                -1,
            ),
            (
                r#"(defn main [] -> i32
  (let [a: (Array i32 3) (array i32 1 2 3)]
    (aget a 3)))"#,
                3,
            ),
            (
                r#"(defn main [] -> i32
  (let [a: (Array i32 3) (array i32 1 2 3)]
    (do
      (aset! a -1 9)
      0)))"#,
                -1,
            ),
            (
                r#"(defn main [] -> i32
  (let [a: (Array i32 3) (array i32 1 2 3)]
    (do
      (aset! a 3 9)
      0)))"#,
                3,
            ),
        ];
        for (src, want_index) in cases {
            match check_src(src).expect_err("constant out-of-bounds index must be rejected") {
                TypeError::ArrayIndexOutOfBounds { index, len, span } => {
                    assert_eq!(index, *want_index);
                    assert_eq!(len, 3);
                    assert!(span.end > span.start, "empty error span");
                }
                other => panic!("expected ArrayIndexOutOfBounds, got {other:?}\nsrc: {src}"),
            }
        }

        let ok = r#"
(defn main [] -> i32
  (let [a: (Array i32 3) (array i32 1 2 3), i: i32 3]
    (do
      (aset! a 2 30)
      (aset! a i 9)
      (+ (aget a 0) (aget a i)))))
"#;
        assert!(
            check_src(ok).is_ok(),
            "in-bounds and dynamic indices must pass"
        );
    }

    #[test]
    fn trait_with_complete_impl_passes() {
        let src = r#"
(trait Show
  (show [self] -> str))
(impl Show for i32
  (show [self] -> str "i32"))
(defn main [] -> i32
  (do (println (show 1)) 0))
"#;
        assert!(check_src(src).is_ok());
    }

    #[test]
    fn trait_impl_missing_method_is_rejected() {
        let src = r#"
(trait Show
  (show [self] -> str)
  (debug [self] -> str))
(impl Show for i32
  (show [self] -> str "i32"))
(defn main [] -> i32 0)
"#;
        let err = check_src(src).expect_err("missing impl method should be rejected");
        match err {
            TypeError::MissingImplMethod {
                trait_name,
                method,
                ty,
                ..
            } => {
                assert_eq!(trait_name, "Show");
                assert_eq!(method, "debug");
                assert_eq!(ty, Type::I32);
            }
            other => panic!("expected MissingImplMethod, got {other:?}"),
        }
    }

    #[test]
    fn trait_methods_require_bare_self_receiver() {
        for src in [
            r#"(trait Show (show [x: i32] -> str)) (defn main [] -> i32 0)"#,
            r#"(trait Show (show [] -> str)) (defn main [] -> i32 0)"#,
        ] {
            let err = check_src(src).expect_err("non-bare-self trait receiver should be rejected");
            match err {
                TypeError::InvalidTraitMethodReceiver {
                    trait_name, method, ..
                } => {
                    assert_eq!(trait_name, "Show");
                    assert_eq!(method, "show");
                }
                other => panic!("expected InvalidTraitMethodReceiver, got {other:?}"),
            }
        }
    }

    #[test]
    fn typed_self_is_rejected_in_trait_and_impl() {
        let trait_src = r#"
(trait Show
  (show [self: i32] -> str))
(defn main [] -> i32 0)
"#;
        let err = check_src(trait_src).expect_err("typed self in trait should be rejected");
        assert!(
            matches!(&err, TypeError::InvalidTraitMethodReceiver { method, .. } if method.as_str() == "show"),
            "unexpected error {err:?}"
        );

        for src in [
            r#"
(trait Show
  (show [self] -> str))
(impl Show for i32
  (show [self: i32] -> str "i32"))
(defn main [] -> i32 0)
"#,
            r#"
(trait Show
  (show [self] -> str))
(impl Show for i32
  (show [x: i32] -> str "i32"))
(defn main [] -> i32 0)
"#,
        ] {
            let err = check_src(src).expect_err("non-bare-self impl receiver should be rejected");
            match err {
                TypeError::InvalidImplMethodReceiver {
                    trait_name,
                    method,
                    ty,
                    ..
                } => {
                    assert_eq!(trait_name, "Show");
                    assert_eq!(method, "show");
                    assert_eq!(ty, Type::I32);
                }
                other => panic!("expected InvalidImplMethodReceiver, got {other:?}"),
            }
        }
    }

    #[test]
    fn trait_method_name_cannot_collide_with_builtin_or_special_form() {
        for (src, method) in [
            (
                r#"(trait Bad (println [self] -> str)) (defn main [] -> i32 0)"#,
                "println",
            ),
            (
                r#"(trait Bad (if [self] -> str)) (defn main [] -> i32 0)"#,
                "if",
            ),
        ] {
            let err = check_src(src).expect_err("colliding trait method should be rejected");
            match err {
                TypeError::TraitMethodNameCollision(name, _) => assert_eq!(name, method),
                other => panic!("expected TraitMethodNameCollision, got {other:?}"),
            }
        }
    }

    #[test]
    fn extra_impl_method_is_still_rejected() {
        let src = r#"
(trait Show
  (show [self] -> str))
(impl Show for i32
  (show [self] -> str "i32")
  (extra [self] -> str "no"))
(defn main [] -> i32 0)
"#;
        let err = check_src(src).expect_err("extra impl method should be rejected");
        match err {
            TypeError::MethodNotInTrait(method, trait_name, _) => {
                assert_eq!(method, "extra");
                assert_eq!(trait_name, "Show");
            }
            other => panic!("expected MethodNotInTrait, got {other:?}"),
        }
    }

    #[test]
    fn reserved_names_are_rejected_across_definition_kinds() {
        let cases: &[(&str, &str)] = &[
            (
                r#"(defn println [x: i32] -> i32 x) (defn main [] -> i32 0)"#,
                "println",
            ),
            (
                r#"(defn + [x: i32, y: i32] -> i32 x) (defn main [] -> i32 0)"#,
                "+",
            ),
            (
                r#"(defn __puts [x: i32] -> i32 x) (defn main [] -> i32 0)"#,
                "__puts",
            ),
            (
                r#"(defn risp_str_len [x: i32] -> i32 x) (defn main [] -> i32 0)"#,
                "risp_str_len",
            ),
            (
                r#"(defn Box [T] [x: T] -> T x) (defn main [] -> i32 0)"#,
                "Box",
            ),
            (r#"(def println: i32 1) (defn main [] -> i32 0)"#, "println"),
            (
                r#"(struct println [x: i32]) (defn main [] -> i32 (println 1))"#,
                "println",
            ),
            (r#"(struct i32 [x: i32]) (defn main [] -> i32 0)"#, "i32"),
            (r#"(enum if A) (defn main [] -> i32 0)"#, "if"),
            (r#"(enum E println) (defn main [] -> i32 0)"#, "println"),
            (
                r#"(extern "C" risp_foo [x: i32] -> i32) (defn main [] -> i32 0)"#,
                "risp_foo",
            ),
            (
                r#"(trait __Bad (show [self] -> str)) (defn main [] -> i32 0)"#,
                "__Bad",
            ),
            (
                r#"(trait Bad (__hidden [self] -> str)) (defn main [] -> i32 0)"#,
                "__hidden",
            ),
            (
                r#"
(trait Show
  (show [self] -> str))
(impl Show for i32
  (show [self] -> str "x")
  (__extra [self] -> str "x"))
(defn main [] -> i32 0)
"#,
                "__extra",
            ),
        ];
        for (src, expected) in cases {
            let err = check_src(src).expect_err("reserved definition name should be rejected");
            match err {
                TypeError::ReservedName(name, _) => {
                    assert_eq!(&name, expected, "src: {src}");
                }
                other => {
                    panic!("expected ReservedName for {expected:?}, got {other:?}\nsrc: {src}")
                }
            }
        }
    }

    #[test]
    fn non_reserved_and_qualified_names_are_allowed() {
        let src = r#"
(extern "C" abs [x: i32] -> i32)
(defn math/add [x: i32, y: i32] -> i32 (+ x y))
(struct Point [x: i32])
(defn main [] -> i32
  (math/add (abs (field (Point 1) x)) 2))
"#;
        assert!(check_src(src).is_ok());
    }

    #[test]
    fn struct_constructor_does_not_shadow_builtin() {
        // The struct declaration itself is rejected; the call is never resolved as a ctor.
        let err = check_src(r#"(struct println [x: i32]) (defn main [] -> i32 (println 1))"#)
            .expect_err("struct named like builtin must be rejected");
        assert!(matches!(&err, TypeError::ReservedName(name, _) if name == "println"));
    }

    #[test]
    fn unit_is_rejected_in_value_parameter_positions() {
        let cases: &[(&str, &str)] = &[
            (
                r#"(defn f [x: unit] -> i32 0) (defn main [] -> i32 0)"#,
                "parameter",
            ),
            (
                r#"(defn f [T] [x: unit] -> i32 0) (defn main [] -> i32 0)"#,
                "parameter",
            ),
            (
                r#"(extern "C" f [x: unit] -> i32) (defn main [] -> i32 0)"#,
                "parameter",
            ),
            (
                r#"(trait T (m [self, x: unit] -> i32)) (defn main [] -> i32 0)"#,
                "parameter",
            ),
            (
                r#"
(trait T
  (m [self, x: i32] -> i32))
(impl T for i32
  (m [self, x: unit] -> i32 0))
(defn main [] -> i32 0)
"#,
                "parameter",
            ),
            (
                r#"(defn f [x: (Box unit)] -> i32 0) (defn main [] -> i32 0)"#,
                "parameter",
            ),
            (
                r#"(trait T (m [self] -> i32)) (impl T for unit (m [self] -> i32 0)) (defn main [] -> i32 0)"#,
                "impl target",
            ),
        ];
        for (src, what_part) in cases {
            let err = check_src(src).expect_err("unit value position should be rejected");
            match err {
                TypeError::InvalidUnitPosition { what, .. } => {
                    assert!(what.contains(what_part), "what={what:?}, src: {src}");
                }
                other => panic!("expected InvalidUnitPosition, got {other:?}\nsrc: {src}"),
            }
        }
    }

    #[test]
    fn unit_remains_legal_as_return_and_expression_result() {
        let src = r#"
(enum E
  A
  B)
(defn f [] -> unit (do))
(defn g [c: bool] -> unit (if c (do) (do)))
(defn h [e: E] -> unit
  (match e
    (A (do))
    (B (do))))
(defn main [] -> i32 0)
"#;
        assert!(check_src(src).is_ok());
    }

    #[test]
    fn unit_let_binding_is_rejected() {
        let src = r#"(defn main [] -> i32 (let [x: unit (do)] 0))"#;
        let err = check_src(src).expect_err("unit local binding should be rejected");
        assert!(
            matches!(err, TypeError::InvalidUnitPosition { .. }),
            "unexpected error {err:?}"
        );
    }

    #[test]
    fn generic_inference_rejects_unit_type_argument() {
        for call in ["(id (do))", r#"(id (println "x"))"#] {
            let src = format!(r#"(defn id [T] [x: T] -> T x) (defn main [] -> i32 (do {call} 0))"#);
            let err = check_src(&src).expect_err("unit generic type arg should be rejected");
            match err {
                TypeError::InvalidUnitPosition { what, .. } => {
                    assert!(what.contains("generic type argument"), "what={what:?}");
                }
                other => panic!("expected InvalidUnitPosition for {call}, got {other:?}"),
            }
        }
    }

    fn boxed_i32(levels: usize) -> String {
        let mut expr = String::from("0");
        for _ in 0..levels {
            expr = format!("(box {expr})");
        }
        expr
    }

    #[test]
    fn growing_recursive_generic_is_rejected_by_depth_limit() {
        let src = r#"
(defn f [T] [x: T] -> i32 (f (box x)))
(defn main [] -> i32 (f 0))
"#;
        let err = check_src(src).expect_err("growing recursive generic must be rejected");
        match err {
            TypeError::GenericInstantiationLimit { name, detail, .. } => {
                assert_eq!(name, "f");
                assert!(detail.contains("nesting depth"), "detail={detail:?}");
            }
            other => panic!("expected GenericInstantiationLimit, got {other:?}"),
        }
    }

    #[test]
    fn same_type_recursive_generic_reuses_cached_instance() {
        let src = r#"
(defn f [T] [x: T] -> i32 (f x))
(defn main [] -> i32 (f 0))
"#;
        assert!(check_src(src).is_ok());
    }

    #[test]
    fn normal_generic_call_still_passes() {
        let src = r#"
(defn id [T] [x: T] -> T x)
(defn main [] -> i32 (id 1))
"#;
        assert!(check_src(src).is_ok());
    }

    #[test]
    fn generic_type_depth_boundary() {
        let allowed = format!(
            r#"
(defn f [T] [x: T] -> i32 0)
(defn main [] -> i32 (f {}))
"#,
            boxed_i32(MAX_GENERIC_TYPE_DEPTH - 1)
        );
        assert!(
            check_src(&allowed).is_ok(),
            "depth == MAX should be allowed"
        );

        let rejected = format!(
            r#"
(defn f [T] [x: T] -> i32 0)
(defn main [] -> i32 (f {}))
"#,
            boxed_i32(MAX_GENERIC_TYPE_DEPTH)
        );
        let err = check_src(&rejected).expect_err("depth > MAX must be rejected");
        match err {
            TypeError::GenericInstantiationLimit { name, detail, .. } => {
                assert_eq!(name, "f");
                assert!(detail.contains("nesting depth"), "detail={detail:?}");
            }
            other => panic!("expected GenericInstantiationLimit, got {other:?}"),
        }
    }

    fn many_instances_src(count: usize) -> String {
        let mut src = String::from("(defn f [T] [x: T] -> i32 0)\n");
        for i in 0..count {
            src.push_str(&format!("(struct S{i} [v: i32])\n"));
        }
        src.push_str("(defn main [] -> i32 (do\n");
        for i in 0..count {
            src.push_str(&format!("  (f (S{i} 0))\n"));
        }
        src.push_str("  0))\n");
        src
    }

    #[test]
    fn generic_instance_count_boundary() {
        let allowed = many_instances_src(MAX_GENERIC_INSTANCES);
        assert!(
            check_src(&allowed).is_ok(),
            "instance count == MAX should be allowed"
        );

        let rejected = many_instances_src(MAX_GENERIC_INSTANCES + 1);
        let err = check_src(&rejected).expect_err("instance count > MAX must be rejected");
        match err {
            TypeError::GenericInstantiationLimit { name, detail, .. } => {
                assert_eq!(name, "f");
                assert!(detail.contains("too many"), "detail={detail:?}");
            }
            other => panic!("expected GenericInstantiationLimit, got {other:?}"),
        }
    }

    #[test]
    fn duplicate_parameters_are_rejected() {
        let cases: &[(&str, &str)] = &[
            (
                r#"(defn f [x: i32, x: i32] -> i32 x) (defn main [] -> i32 0)"#,
                "x",
            ),
            (
                r#"(defn f [T] [x: T, x: T] -> T x) (defn main [] -> i32 0)"#,
                "x",
            ),
            (
                r#"(extern "C" f [x: i32, x: i32] -> i32) (defn main [] -> i32 0)"#,
                "x",
            ),
            (
                r#"(trait T (m [self, x: i32, x: i32] -> i32)) (defn main [] -> i32 0)"#,
                "x",
            ),
            (
                r#"(trait T (m [self, self: i32] -> i32)) (defn main [] -> i32 0)"#,
                "self",
            ),
            (
                r#"(trait T (m [self, self] -> i32)) (defn main [] -> i32 0)"#,
                "self",
            ),
            (
                r#"
(trait T
  (m [self] -> i32))
(impl T for i32
  (m [self, self] -> i32 0))
(defn main [] -> i32 0)
"#,
                "self",
            ),
            (
                r#"
(trait T
  (m [self, x: i32] -> i32))
(impl T for i32
  (m [self, x: i32, x: i32] -> i32 0))
(defn main [] -> i32 0)
"#,
                "x",
            ),
            (
                r#"
(trait T
  (m [self] -> i32))
(impl T for i32
  (m [self, self: i32] -> i32 0))
(defn main [] -> i32 0)
"#,
                "self",
            ),
        ];
        for (src, expected) in cases {
            let err = check_src(src).expect_err("duplicate parameter should be rejected");
            match err {
                TypeError::DuplicateParam(name, _) => {
                    assert_eq!(&name, expected, "src: {src}");
                }
                other => {
                    panic!("expected DuplicateParam for {expected:?}, got {other:?}\nsrc: {src}")
                }
            }
        }
    }

    #[test]
    fn sequential_let_shadowing_remains_allowed() {
        let src = r#"(defn main [] -> i32 (let [x: i32 1, x: i32 (+ x 1)] x))"#;
        assert!(check_src(src).is_ok());
    }

    #[test]
    fn forward_type_references_are_resolved() {
        for src in [
            "(struct A [b: (Box B)]) (struct B [x: i32]) (defn main [] -> i32 0)",
            "(struct A [b: (Box B)]) (struct B [a: (Box A)]) (defn main [] -> i32 0)",
            "(struct A [b: (Rc B)]) (struct B [x: i32]) (defn main [] -> i32 0)",
            "(enum E Wrap (Box S)) (struct S [x: i32]) (defn main [] -> i32 0)",
            "(enum List Nil Cons (Box List)) (defn main [] -> i32 0)",
        ] {
            assert!(check_src(src).is_ok(), "src: {src}");
        }
    }

    #[test]
    fn forward_type_reference_validation_preserves_errors() {
        let dup_struct =
            check_src("(struct A [x: i32]) (struct A [y: i32]) (defn main [] -> i32 0)")
                .expect_err("duplicate struct name should be rejected");
        assert!(
            matches!(&dup_struct, TypeError::Duplicate(name, _) if name == "A"),
            "unexpected error {dup_struct:?}"
        );

        let cross_dup = check_src("(struct A [x: i32]) (enum E A) (defn main [] -> i32 0)")
            .expect_err("variant/type name collision should be rejected");
        assert!(
            matches!(&cross_dup, TypeError::Duplicate(name, _) if name == "A"),
            "unexpected error {cross_dup:?}"
        );

        let unknown = check_src("(struct A [b: (Box Missing)]) (defn main [] -> i32 0)")
            .expect_err("unknown forward type should be rejected");
        assert!(
            matches!(&unknown, TypeError::UndefinedType(name, _) if name == "Missing"),
            "unexpected error {unknown:?}"
        );

        let direct_rec = check_src("(struct A [a: A]) (defn main [] -> i32 0)")
            .expect_err("direct recursive layout should be rejected");
        assert!(
            matches!(&direct_rec, TypeError::BadAdtField(_, _)),
            "unexpected error {direct_rec:?}"
        );

        let empty_enum = check_src("(enum E) (defn main [] -> i32 0)")
            .expect_err("empty enum should still be rejected");
        assert!(
            matches!(&empty_enum, TypeError::EmptyEnum(name, _) if name == "E"),
            "unexpected error {empty_enum:?}"
        );
    }

    #[test]
    fn explicit_enum_bare_named_payload_is_rejected() {
        for src in [
            "(enum E A: Point) (struct Point [x: i32]) (defn main [] -> i32 0)",
            "(struct Point [x: i32]) (enum E A: Point) (defn main [] -> i32 0)",
        ] {
            let err = check_src(src).expect_err("bare Named enum payload should be rejected");
            match &err {
                TypeError::BadAdtField(Type::Named(name), _) => {
                    assert_eq!(name, "Point", "src: {src}");
                }
                other => panic!("expected BadAdtField(Named), got {other:?}\nsrc: {src}"),
            }
        }
    }

    #[test]
    fn explicit_enum_wrapped_named_payload_allows_forward_refs() {
        for src in [
            "(enum E A: (Box Point)) (struct Point [x: i32]) (defn main [] -> i32 0)",
            "(enum E A: (Rc Point)) (struct Point [x: i32]) (defn main [] -> i32 0)",
            "(enum E A: (Weak Point)) (struct Point [x: i32]) (defn main [] -> i32 0)",
        ] {
            assert!(check_src(src).is_ok(), "src: {src}");
        }
    }

    #[test]
    fn main_signature_error_reports_actual_signature_and_span() {
        let src = "(defn main [x: i32] -> i32 0)";
        let mut prog = parser::parse(src).expect("parse");
        let err = TypeCk::new()
            .check_ex(&mut prog, true)
            .expect_err("invalid main signature should be rejected");
        match err {
            TypeError::InvalidMainSignature { found, span } => {
                assert_eq!(found, "[x: i32] -> i32");
                assert_eq!(span.start, 0);
                assert_eq!(span.end, src.len());
            }
            other => panic!("expected InvalidMainSignature, got {other:?}"),
        }

        let src = "(defn main [] -> i64 0)";
        let mut prog = parser::parse(src).expect("parse");
        let err = TypeCk::new()
            .check_ex(&mut prog, true)
            .expect_err("wrong main return should be rejected");
        match err {
            TypeError::InvalidMainSignature { found, span } => {
                assert_eq!(found, "[] -> i64");
                assert_eq!(span.start, 0);
            }
            other => panic!("expected InvalidMainSignature, got {other:?}"),
        }

        let no_main = check_src("(defn f [] -> i32 0)").expect_err("missing main should fail");
        assert!(
            matches!(&no_main, TypeError::NoMain),
            "unexpected error {no_main:?}"
        );

        let mut prog = parser::parse("(defn f [] -> i32 0)").expect("parse");
        assert!(TypeCk::new().check_ex(&mut prog, false).is_ok());
        assert!(check_src("(defn main [] -> i32 0)").is_ok());
    }

    #[test]
    fn moving_field_out_of_shared_ref_is_rejected() {
        let src = r#"
(struct Holder [b: (Box i32), n: i32])

(defn main [] -> i32
  (let [h: Holder (Holder (box 1) 2)]
    (unbox (field (borrow h) b))))
"#;
        let err = check_src(src).expect_err("moving a field out of a ref should fail");
        match err {
            TypeError::MoveOutOfRef(span) => {
                let expected = src.find("(field (borrow h) b)").unwrap();
                assert_eq!(span.start, expected);
            }
            other => panic!("expected MoveOutOfRef, got {other:?}"),
        }
    }

    #[test]
    fn copy_field_through_shared_ref_is_allowed() {
        let src = r#"
(struct Point [x: i32, y: i32])

(defn sum [r: (Ref Point)] -> i32
  (+ (field r x) (field r y)))

(defn main [] -> i32
  (let [p: Point (Point 3 4)]
    (+ (sum (borrow p)) (field (borrow p) x))))
"#;
        assert!(check_src(src).is_ok());
    }

    #[test]
    fn moving_box_field_twice_is_rejected() {
        let src = r#"
(struct Holder [b: (Box i32)])

(defn main [] -> i32
  (let [h: Holder (Holder (box 1))]
    (do
      (unbox (field h b))
      (unbox (field h b)))))
"#;
        let err = check_src(src).expect_err("second move of a field should fail");
        match err {
            TypeError::UseAfterMove(name, _) => assert_eq!(name, "h"),
            other => panic!("expected UseAfterMove, got {other:?}"),
        }
    }

    #[test]
    fn using_struct_after_field_move_is_rejected() {
        let src = r#"
(struct Holder [b: (Box i32), n: i32])

(defn take [h: Holder] -> i32 0)

(defn main [] -> i32
  (let [h: Holder (Holder (box 1) 2)]
    (do
      (unbox (field h b))
      (take h))))
"#;
        let err = check_src(src).expect_err("using a struct after moving a field should fail");
        match err {
            TypeError::UseAfterMove(name, _) => assert_eq!(name, "h"),
            other => panic!("expected UseAfterMove, got {other:?}"),
        }
    }

    #[test]
    fn copy_fields_can_be_read_repeatedly() {
        let src = r#"
(struct Point [x: i32, y: i32])

(defn main [] -> i32
  (let [p: Point (Point 3 4)]
    (+ (field p x)
       (+ (field p y)
          (+ (field p x) (field p y))))))
"#;
        assert!(check_src(src).is_ok());
    }

    #[test]
    fn set_to_ref_local_is_rejected() {
        let src = r#"
(struct Point [x: i32])

(defn touch [p: Point] -> i32
  (let [r: (Ref Point) (borrow p)]
    (do
      (set! r (borrow p))
      (field r x))))

(defn main [] -> i32 0)
"#;
        let err = check_src(src).expect_err("set! on a Ref local should fail");
        match err {
            TypeError::AssignRef(name, span) => {
                assert_eq!(name, "r");
                let expected = src.find("(set! r (borrow p))").unwrap();
                assert_eq!(span.start, expected);
            }
            other => panic!("expected AssignRef, got {other:?}"),
        }
    }

    #[test]
    fn let_bound_borrow_and_ref_param_are_allowed() {
        let src = r#"
(struct Point [x: i32, y: i32])

(defn point-x [r: (Ref Point)] -> i32
  (field r x))

(defn main [] -> i32
  (let [p: Point (Point 3 4)]
    (let [r: (Ref Point) (borrow p)]
      (+ (point-x (borrow p)) (+ (field r x) (field r y))))))
"#;
        assert!(check_src(src).is_ok());
    }

    #[test]
    fn reassigning_borrowed_source_is_rejected() {
        let src = r#"
(struct Point [x: i32, y: i32])

(defn main [] -> i32
  (let [p: Point (Point 3 4)
        r: (Ref Point) (borrow p)]
    (do
      (set! p (Point 7 8))
      (field r x))))
"#;
        let err = check_src(src).expect_err("set! on a borrowed local should fail");
        match err {
            TypeError::AssignWhileBorrowed(name, span) => {
                assert_eq!(name, "p");
                let expected = src.find("(set! p").unwrap();
                assert_eq!(span.start, expected);
            }
            other => panic!("expected AssignWhileBorrowed, got {other:?}"),
        }
    }

    #[test]
    fn moving_borrowed_source_is_rejected() {
        let moved_var = r#"
(struct Point [x: i32, y: i32])

(defn take [p: Point] -> i32
  (field p x))

(defn main [] -> i32
  (let [p: Point (Point 3 4)
        r: (Ref Point) (borrow p)]
    (do
      (take p)
      (field r x))))
"#;
        let err = check_src(moved_var).expect_err("moving a borrowed local should fail");
        match err {
            TypeError::MoveWhileBorrowed(name, span) => {
                assert_eq!(name, "p");
                let expected = moved_var.find("(take p)").unwrap() + "(take ".len();
                assert_eq!(span.start, expected);
            }
            other => panic!("expected MoveWhileBorrowed, got {other:?}"),
        }

        let moved_field = r#"
(struct Holder [b: (Box i32), n: i32])

(defn main [] -> i32
  (let [h: Holder (Holder (box 1) 2)
        r: (Ref Holder) (borrow h)]
    (do
      (unbox (field h b))
      (field r n))))
"#;
        let err = check_src(moved_field).expect_err("moving a borrowed field should fail");
        match err {
            TypeError::MoveWhileBorrowed(name, span) => {
                assert_eq!(name, "h");
                let expected = moved_field.find("(field h b)").unwrap();
                assert_eq!(span.start, expected);
            }
            other => panic!("expected MoveWhileBorrowed, got {other:?}"),
        }
    }

    #[test]
    fn borrowing_moved_source_is_rejected() {
        let src = r#"
(struct Point [x: i32, y: i32])

(defn take [p: Point] -> i32
  (field p x))

(defn main [] -> i32
  (let [p: Point (Point 3 4)]
    (do
      (take p)
      (let [r: (Ref Point) (borrow p)]
        (field r x)))))
"#;
        let err = check_src(src).expect_err("borrowing a moved local should fail");
        match err {
            TypeError::UseAfterMove(name, _) => assert_eq!(name, "p"),
            other => panic!("expected UseAfterMove, got {other:?}"),
        }
    }

    #[test]
    fn borrow_and_move_in_same_call_arguments_are_rejected() {
        let move_after_borrow = r#"
(struct Point [x: i32, y: i32])

(defn take-both [r: (Ref Point), p: Point] -> i32
  (field p x))

(defn main [] -> i32
  (let [p: Point (Point 3 4)]
    (take-both (borrow p) p)))
"#;
        let err = check_src(move_after_borrow)
            .expect_err("moving a local after borrowing it in the same call should fail");
        match err {
            TypeError::MoveWhileBorrowed(name, _) => assert_eq!(name, "p"),
            other => panic!("expected MoveWhileBorrowed, got {other:?}"),
        }

        let move_before_borrow = r#"
(struct Point [x: i32, y: i32])

(defn take-both [p: Point, r: (Ref Point)] -> i32
  (field p x))

(defn main [] -> i32
  (let [p: Point (Point 3 4)]
    (take-both p (borrow p))))
"#;
        let err = check_src(move_before_borrow)
            .expect_err("borrowing a local moved earlier in the same call should fail");
        match err {
            TypeError::UseAfterMove(name, _) => assert_eq!(name, "p"),
            other => panic!("expected UseAfterMove, got {other:?}"),
        }
    }

    #[test]
    fn ref_escaping_nested_let_scope_is_rejected() {
        let src = r#"
(struct Point [x: i32, y: i32])

(defn main [] -> i32
  (let [r: (Ref Point)
        (let [p: Point (Point 3 4)]
          (borrow p))]
    (field r x)))
"#;
        let err = check_src(src).expect_err("Ref escaping its source scope should fail");
        match err {
            TypeError::RefOutlivesSource { local, span } => {
                assert_eq!(local, "p");
                let expected = src.find("(borrow p)").unwrap();
                assert_eq!(span.start, expected);
            }
            other => panic!("expected RefOutlivesSource, got {other:?}"),
        }
    }

    #[test]
    fn same_scope_ref_binding_and_scope_end_lifetime_are_allowed() {
        let same_scope = r#"
(struct Point [x: i32, y: i32])

(defn main [] -> i32
  (let [p: Point (Point 3 4)
        r: (Ref Point) (borrow p)]
    (+ (field p x) (field r y))))
"#;
        assert!(check_src(same_scope).is_ok());

        let scope_ends = r#"
(struct Point [x: i32, y: i32])

(defn main [] -> i32
  (let [p: Point (Point 1 2)]
    (do
      (let [r: (Ref Point) (borrow p)]
        (field r x))
      (set! p (Point 3 4))
      (let [q: Point p]
        (field q y)))))
"#;
        assert!(check_src(scope_ends).is_ok());
    }

    #[test]
    fn branch_and_loop_borrow_tracking_stays_consistent() {
        let if_borrow_released = r#"
(struct Point [x: i32, y: i32])

(defn touch [r: (Ref Point)] -> i32
  (field r x))

(defn main [] -> i32
  (let [p: Point (Point 3 4)]
    (do
      (if true (touch (borrow p)) 0)
      (set! p (Point 5 6))
      0)))
"#;
        assert!(
            check_src(if_borrow_released).is_ok(),
            "temporary borrow in an if branch should end after the branch"
        );

        let if_scoped_ref_clears = r#"
(struct Point [x: i32, y: i32])

(defn touch [r: (Ref Point)] -> i32
  (field r x))

(defn main [] -> i32
  (let [p: Point (Point 3 4)]
    (do
      (if true
        (let [r: (Ref Point) (borrow p)] (touch r))
        (field p x))
      (set! p (Point 5 6))
      (field p x))))
"#;
        assert!(check_src(if_scoped_ref_clears).is_ok());

        let match_borrow_released = r#"
(struct Point [x: i32, y: i32])
(enum Opt None Some i32)

(defn touch [r: (Ref Point)] -> i32
  (field r x))

(defn main [] -> i32
  (let [p: Point (Point 3 4)
        o: Opt (Some 1)]
    (do
      (match o
        (None 0)
        (Some n (touch (borrow p))))
      (set! p (Point 5 6))
      0)))
"#;
        assert!(
            check_src(match_borrow_released).is_ok(),
            "temporary borrow in a match arm should end after the arm"
        );

        let loop_borrow_clears = r#"
(struct Point [x: i32, y: i32])

(defn touch [r: (Ref Point)] -> i32
  (field r x))

(defn main [] -> i32
  (let [p: Point (Point 3 4)
        i: i32 0]
    (do
      (while (< i 1)
        (do
          (touch (borrow p))
          (set! p (Point 5 6))
          (set! i (+ i 1))))
      (let [q: Point p]
        (field q x)))))
"#;
        assert!(check_src(loop_borrow_clears).is_ok());
    }

    #[test]
    fn temporary_borrows_release_after_enclosing_expression() {
        let set_after_call = r#"
(struct Point [x: i32, y: i32])

(defn touch [r: (Ref Point)] -> i32
  (field r x))

(defn main [] -> i32
  (let [p: Point (Point 3 4)]
    (do
      (touch (borrow p))
      (set! p (Point 5 6))
      (let [q: Point p]
        (field q x)))))
"#;
        assert!(check_src(set_after_call).is_ok());

        let discarded_and_field_borrows = r#"
(struct Point [x: i32, y: i32])

(defn main [] -> i32
  (let [p: Point (Point 3 4)]
    (do
      (borrow p)
      (field (borrow p) x)
      (set! p (Point 5 6))
      (field p x))))
"#;
        assert!(check_src(discarded_and_field_borrows).is_ok());

        let while_cond_borrow = r#"
(struct Point [x: i32, y: i32])

(defn touch [r: (Ref Point)] -> i32
  (field r x))

(defn main [] -> i32
  (let [p: Point (Point 3 4)
        i: i32 0]
    (do
      (while (= (touch (borrow p)) 3)
        (do
          (set! p (Point 5 6))
          (set! i (+ i 1))))
      (field p x))))
"#;
        assert!(check_src(while_cond_borrow).is_ok());

        let discarded_branch_borrows = r#"
(struct Point [x: i32, y: i32])
(enum Opt None Some i32)

(defn main [] -> i32
  (let [p: Point (Point 1 2)
        o: Opt (Some 1)]
    (do
      (if true (borrow p) (borrow p))
      (match o
        (None (borrow p))
        (Some n (borrow p)))
      (set! p (Point 3 4))
      (field p x))))
"#;
        assert!(check_src(discarded_branch_borrows).is_ok());

        let loop_ref_scope_releases = r#"
(struct Point [x: i32, y: i32])

(defn main [] -> i32
  (let [p: Point (Point 1 2)]
    (do
      (loop
        (let [r: (Ref Point) (borrow p)]
          (do
            (field r x)
            (break))))
      (set! p (Point 3 4))
      (field p y))))
"#;
        assert!(check_src(loop_ref_scope_releases).is_ok());
    }

    #[test]
    fn let_bound_ref_alias_keeps_borrow_until_both_scopes_end() {
        let both_live_move_rejected = r#"
(struct Point [x: i32, y: i32])

(defn take [p: Point] -> i32
  (field p x))

(defn main [] -> i32
  (let [p: Point (Point 1 2)]
    (let [r: (Ref Point) (borrow p)]
      (let [r2: (Ref Point) r]
        (do
          (take p)
          (field r2 x))))))
"#;
        let err = check_src(both_live_move_rejected)
            .expect_err("moving p while both aliases are live should fail");
        match err {
            TypeError::MoveWhileBorrowed(name, _) => assert_eq!(name, "p"),
            other => panic!("expected MoveWhileBorrowed, got {other:?}"),
        }

        let single_live_assign_rejected = r#"
(struct Point [x: i32, y: i32])

(defn main [] -> i32
  (let [p: Point (Point 1 2)]
    (let [r: (Ref Point) (borrow p)]
      (do
        (let [r2: (Ref Point) r]
          (field r2 x))
        (set! p (Point 3 4))
        (field r y)))))
"#;
        let err = check_src(single_live_assign_rejected)
            .expect_err("assigning p while the outer alias is still live should fail");
        match err {
            TypeError::AssignWhileBorrowed(name, _) => assert_eq!(name, "p"),
            other => panic!("expected AssignWhileBorrowed, got {other:?}"),
        }

        let both_scopes_end = r#"
(struct Point [x: i32, y: i32])

(defn main [] -> i32
  (let [p: Point (Point 1 2)]
    (do
      (let [r: (Ref Point) (borrow p)]
        (let [r2: (Ref Point) r]
          (do
            (field r2 x)
            (field r y))))
      (set! p (Point 3 4))
      (let [q: Point p]
        (field q y)))))
"#;
        assert!(check_src(both_scopes_end).is_ok());
    }

    #[test]
    fn branch_ref_results_own_borrow_tokens() {
        let if_same_source_set_rejected = r#"
(struct Point [x: i32, y: i32])

(defn main [] -> i32
  (let [p: Point (Point 3 4)]
    (let [r: (Ref Point) (if true (borrow p) (borrow p))]
      (do
        (set! p (Point 5 6))
        (field r x)))))
"#;
        let err = check_src(if_same_source_set_rejected)
            .expect_err("if result Ref should keep p borrowed while r lives");
        match err {
            TypeError::AssignWhileBorrowed(name, _) => assert_eq!(name, "p"),
            other => panic!("expected AssignWhileBorrowed, got {other:?}"),
        }

        let if_same_source_released = r#"
(struct Point [x: i32, y: i32])

(defn main [] -> i32
  (let [p: Point (Point 3 4)]
    (do
      (let [r: (Ref Point) (if true (borrow p) (borrow p))]
        (field r x))
      (set! p (Point 5 6))
      (let [q: Point p]
        (field q y)))))
"#;
        assert!(check_src(if_same_source_released).is_ok());

        let if_distinct_sources_rejected = |marked_src: &str| {
            let src = format!(
                r#"
(struct Point [x: i32, y: i32])

(defn main [] -> i32
  (let [p: Point (Point 1 2)
        q: Point (Point 3 4)]
    (let [r: (Ref Point) (if true (borrow p) (borrow q))]
      (do
        {marked_src}
        (field r x)))))
"#
            );
            check_src(&src).expect_err("both borrowed sources must stay borrowed")
        };
        for (name, marked) in [("p", "(set! p (Point 5 6))"), ("q", "(set! q (Point 5 6))")] {
            match if_distinct_sources_rejected(marked) {
                TypeError::AssignWhileBorrowed(actual, _) => assert_eq!(actual, name),
                other => panic!("expected AssignWhileBorrowed({name}), got {other:?}"),
            }
        }

        let if_distinct_sources_released = r#"
(struct Point [x: i32, y: i32])

(defn main [] -> i32
  (let [p: Point (Point 1 2)
        q: Point (Point 3 4)]
    (do
      (let [r: (Ref Point) (if true (borrow p) (borrow q))]
        (field r x))
      (set! p (Point 5 6))
      (set! q (Point 7 8))
      (let [a: Point p
            b: Point q]
        (+ (field a x) (field b y))))))
"#;
        assert!(check_src(if_distinct_sources_released).is_ok());

        let if_alias_and_fresh = r#"
(struct Point [x: i32, y: i32])

(defn main [] -> i32
  (let [p: Point (Point 1 2)
        q: Point (Point 3 4)]
    (let [r: (Ref Point) (borrow p)]
      (do
        (let [s: (Ref Point) (if true r (borrow q))]
          (do
            (field s x)
            (field r x)))
        (set! q (Point 5 6))
        (field r y)))))
"#;
        assert!(check_src(if_alias_and_fresh).is_ok());

        let match_ref_result = r#"
(struct Point [x: i32, y: i32])
(enum Opt None Some i32)

(defn main [] -> i32
  (let [p: Point (Point 3 4)
        o: Opt (Some 1)]
    (do
      (let [r: (Ref Point)
            (match o
              (None (borrow p))
              (Some n (borrow p)))]
        (field r x))
      (set! p (Point 5 6))
      (field p y))))
"#;
        assert!(check_src(match_ref_result).is_ok());

        let match_ref_result_blocks = r#"
(struct Point [x: i32, y: i32])
(enum Opt None Some i32)

(defn main [] -> i32
  (let [p: Point (Point 3 4)
        o: Opt (Some 1)]
    (let [r: (Ref Point)
          (match o
            (None (borrow p))
            (Some n (borrow p)))]
      (do
        (set! p (Point 5 6))
        (field r x)))))
"#;
        let err = check_src(match_ref_result_blocks)
            .expect_err("match result Ref should keep p borrowed while r lives");
        match err {
            TypeError::AssignWhileBorrowed(name, _) => assert_eq!(name, "p"),
            other => panic!("expected AssignWhileBorrowed, got {other:?}"),
        }
    }

    #[test]
    fn shadowing_a_borrowed_local_is_rejected() {
        let src = r#"
(struct Point [x: i32, y: i32])

(defn main [] -> i32
  (let [p: Point (Point 1 2)
        r: (Ref Point) (borrow p)]
    (let [p: Point (Point 3 4)]
      (field r x))))
"#;
        let err = check_src(src).expect_err("shadowing a borrowed source should fail");
        match err {
            TypeError::BorrowShadowed(name, _) => assert_eq!(name, "p"),
            other => panic!("expected BorrowShadowed, got {other:?}"),
        }
    }

    #[test]
    fn loop_carried_move_of_outer_local_is_rejected() {
        let cases: &[(&str, &str, &str, &str)] = &[
            (
                "loop box",
                r#"
(defn main [] -> i32
  (let [b: (Box i32) (box 1)]
    (do
      (loop
        (unbox b))
      0)))
"#,
                "b",
                "(unbox b)",
            ),
            (
                "while body box",
                r#"
(defn main [] -> i32
  (let [b: (Box i32) (box 1), i: i32 0]
    (do
      (while (< i 1)
        (unbox b))
      0)))
"#,
                "b",
                "(unbox b)",
            ),
            (
                "while condition box",
                r#"
(defn main [] -> i32
  (let [b: (Box i32) (box 1)]
    (do
      (while (= (unbox b) 0)
        0)
      0)))
"#,
                "b",
                "(= (unbox b) 0)",
            ),
            (
                "loop struct field",
                r#"
(struct Holder [b: (Box i32)])

(defn main [] -> i32
  (let [h: Holder (Holder (box 1))]
    (do
      (loop
        (unbox (field h b)))
      0)))
"#,
                "h",
                "(unbox (field h b))",
            ),
            (
                "nested inner loop",
                r#"
(defn main [] -> i32
  (let [i: i32 0]
    (do
      (while (< i 1)
        (let [b: (Box i32) (box 1)]
          (do
            (while (< i 1)
              (unbox b))
            (unbox b))))
      0)))
"#,
                "b",
                "(unbox b)",
            ),
        ];
        for (label, src, expected_name, marker) in cases {
            let err = check_src(src).expect_err(label);
            match err {
                TypeError::UseAfterMove(name, span) => {
                    assert_eq!(&name, expected_name, "{label}: src: {src}");
                    let expected_start = src.find(marker).unwrap();
                    assert_eq!(
                        span.start, expected_start,
                        "{label}: error span should point at the loop body/condition"
                    );
                }
                other => panic!("{label}: expected UseAfterMove, got {other:?}\nsrc: {src}"),
            }
        }
    }

    #[test]
    fn moves_of_locals_declared_inside_loop_body_are_allowed() {
        let cases = [
            r#"
(defn main [] -> i32
  (do
    (loop
      (let [b: (Box i32) (box 1)]
        (do
          (unbox b)
          (break))))
    0))
"#,
            r#"
(defn main [] -> i32
  (let [i: i32 0]
    (do
      (while (< i 3)
        (let [b: (Box i32) (box 1)]
          (do
            (set! i (+ i 1))
            (unbox b))))
      0)))
"#,
            r#"
(defn main [] -> i32
  (let [b: (Box i32) (box 1)]
    (do
      (loop
        (let [b: (Box i32) (box 2)]
          (unbox b)))
      (unbox b))))
"#,
            r#"
(defn main [] -> i32
  (let [i: i32 0]
    (do
      (while (< i 2)
        (let [j: i32 0]
          (do
            (while (< j 1)
              (let [b: (Box i32) (box 3)]
                (do
                  (set! j (+ j 1))
                  (unbox b))))
            (set! i (+ i 1)))))
      0)))
"#,
        ];
        for src in cases {
            assert!(check_src(src).is_ok(), "src: {src}");
        }
    }

    #[test]
    fn field_place_borrow_does_not_move_base() {
        let src = r#"
(struct Holder [v: (Vec i32), b: (Box i32), n: i32])

(defn main [] -> i32
  (let [h: Holder (Holder (vec i32) (box 7) 5)]
    (do
      (vpush! (field h v) 1)
      (let [len: i32 (vlen (field h v))
            first: i32 (vget (field h v) 0)
            n: i32 (field h n)]
        (+ (+ len first) n)))))
"#;
        assert!(check_src(src).is_ok());
    }

    #[test]
    fn move_field_place_through_ref_is_rejected() {
        let src = r#"
(struct Holder [v: (Vec i32)])

(defn main [] -> i32
  (let [h: Holder (Holder (vec i32))]
    (vlen (field (borrow h) v))))
"#;
        let err = check_src(src).expect_err("move field through Ref should be rejected");
        assert!(
            matches!(err, TypeError::MoveOutOfRef(_)),
            "expected MoveOutOfRef, got {err:?}"
        );
    }

    #[test]
    fn moving_move_field_once_is_allowed() {
        let src = r#"
(struct Holder [v: (Vec i32), b: (Box i32)])

(defn main [] -> i32
  (let [h: Holder (Holder (vec i32) (box 7))]
    (unbox (field h b))))
"#;
        assert!(check_src(src).is_ok());
    }

    #[test]
    fn ref_return_rejections_are_recursive() {
        let cases = [
            "(defn bad [p: Point] -> (Box (Ref Point)) 0)",
            "(defn bad [p: Point] -> (Rc (Ref Point)) 0)",
            "(defn bad [p: Point] -> (Weak (Ref Point)) 0)",
        ];
        for decl in cases {
            let src = format!("(struct Point [x: i32])\n{decl}\n(defn main [] -> i32 0)\n");
            let err = check_src(&src).expect_err("wrapped Ref return should be rejected");
            assert!(
                matches!(err, TypeError::CannotReturnRef(_)),
                "expected CannotReturnRef, got {err:?}\nsrc: {src}"
            );
        }

        let trait_src = r#"
(struct Point [x: i32])
(trait T (get [self] -> (Box (Ref Point))))
(defn main [] -> i32 0)
"#;
        let err = check_src(trait_src).expect_err("trait wrapped Ref return should be rejected");
        assert!(
            matches!(err, TypeError::CannotReturnRef(_)),
            "expected CannotReturnRef, got {err:?}"
        );

        let generic_inst_src = r#"
(struct Point [x: i32])
(defn wrap [T] [x: T] -> (Box T) (box x))
(defn main [] -> i32
  (let [p: Point (Point 1)]
    (do
      (wrap (borrow p))
      0)))
"#;
        let err =
            check_src(generic_inst_src).expect_err("generic wrapped Ref return should be rejected");
        assert!(
            matches!(err, TypeError::CannotReturnRef(_)),
            "expected CannotReturnRef, got {err:?}"
        );

        let extern_src = r#"
(struct Point [x: i32])
(extern "C" bad [] -> (Box (Ref Point)))
(defn main [] -> i32 0)
"#;
        let err = check_src(extern_src).expect_err("extern wrapped Ref return should be rejected");
        assert!(
            matches!(err, TypeError::BadExternType(..)),
            "expected BadExternType, got {err:?}"
        );
    }

    #[test]
    fn ref_param_recursion_is_allowed() {
        let src = r#"
(struct Holder [x: i32, y: i32])

(defn probe [r: (Ref Holder), depth: i32] -> i32
  (if (<= depth 0)
    (field r x)
    (let [q: Holder (Holder depth depth)]
      (probe (borrow q) (- depth 1)))))

(defn main [] -> i32
  (let [h: Holder (Holder 7 8)]
    (probe (borrow h) 3)))
"#;
        assert!(check_src(src).is_ok());
    }

    #[test]
    fn vec_rvalue_receivers_use_move_semantics() {
        let if_receiver = r#"
(defn main [] -> i32
  (let [v1: (Vec i32) (vec i32), v2: (Vec i32) (vec i32)]
    (do (vpush! v1 10) (vpush! v2 20)
      (let [n: i32 (vlen (if true v1 v2))]
        (do (vpush! v1 30) (+ n (vlen v1)))))))
"#;
        match check_src(if_receiver).expect_err("if receiver moves branches") {
            TypeError::UseAfterMove(name, span) => {
                assert_eq!(name, "v1");
                assert!(span.end > span.start);
            }
            other => panic!("expected UseAfterMove, got {other:?}"),
        }

        let cases = [
            (
                "match",
                r#"
(enum Choice A B)
(defn main [] -> i32
  (let [v: (Vec i32) (vec i32)]
    (let [n: i32 (vlen (match (A) (A v) (B v)))]
      (vlen v))))
"#,
            ),
            (
                "do",
                r#"
(defn main [] -> i32
  (let [v: (Vec i32) (vec i32)]
    (let [n: i32 (vlen (do 1 v))]
      (vlen v))))
"#,
            ),
            (
                "let",
                r#"
(defn main [] -> i32
  (let [v: (Vec i32) (vec i32)]
    (let [n: i32 (vlen (let [w: (Vec i32) (vec i32)] v))]
      (vlen v))))
"#,
            ),
            (
                "vget-if",
                r#"
(defn main [] -> i32
  (let [v1: (Vec i32) (vec i32), v2: (Vec i32) (vec i32)]
    (let [x: i32 (vget (if true v1 v2) 0)]
      (vlen v1))))
"#,
            ),
            (
                "vpush-if",
                r#"
(defn main [] -> i32
  (let [v1: (Vec i32) (vec i32), v2: (Vec i32) (vec i32)]
    (do
      (vpush! (if true v1 v2) 1)
      (vlen v1))))
"#,
            ),
            (
                "vpop-if",
                r#"
(defn main [] -> i32
  (let [v1: (Vec i32) (vec i32), v2: (Vec i32) (vec i32)]
    (let [x: i32 (vpop! (if true v1 v2))]
      (vlen v2))))
"#,
            ),
        ];
        for (label, src) in cases {
            match check_src(src).expect_err(label) {
                TypeError::UseAfterMove(_, span) => assert!(span.end > span.start, "{label}"),
                other => panic!("{label}: expected UseAfterMove, got {other:?}"),
            }
        }

        let ok_cases = [
            r#"
(defn main [] -> i32
  (let [v1: (Vec i32) (vec i32), v2: (Vec i32) (vec i32)]
    (do (vpush! v1 10) (vpush! v2 20)
      (vlen (if true v1 v2)))))
"#,
            r#"
(enum Choice A B)
(defn main [] -> i32
  (let [v: (Vec i32) (vec i32)]
    (vlen (match (A) (A v) (B v)))))
"#,
            r#"
(defn main [] -> i32
  (let [v: (Vec i32) (vec i32)]
    (vlen (do 1 v))))
"#,
        ];
        for src in ok_cases {
            assert!(check_src(src).is_ok(), "src should typecheck: {src}");
        }
    }

    #[test]
    fn field_rvalue_base_uses_move_semantics() {
        let cases = [
            (
                "scalar-if",
                r#"
(struct H [x: i32])
(defn main [] -> i32
  (let [p1: H (H 10), p2: H (H 20)]
    (let [v: i32 (field (if true p1 p2) x)]
      (+ v (field p1 x)))))
"#,
            ),
            (
                "box-if",
                r#"
(struct H [x: i32, b: (Box i32)])
(defn main [] -> i32
  (let [p1: H (H 10 (box 20)), p2: H (H 30 (box 40))]
    (let [v: i32 (field (if true p1 p2) x)]
      (+ v (unbox (field p1 b))))))
"#,
            ),
            (
                "vec-if",
                r#"
(struct H [v: (Vec i32)])
(defn main [] -> i32
  (let [h1: H (H (vec i32)), h2: H (H (vec i32))]
    (let [n: i32 (vlen (field (if true h1 h2) v))]
      (vlen (field h1 v)))))
"#,
            ),
            (
                "let-base",
                r#"
(struct H [x: i32])
(defn main [] -> i32
  (let [p: H (H 10)]
    (let [v: i32 (field (let [q: H p] q) x)]
      (+ v (field p x)))))
"#,
            ),
            (
                "do-base",
                r#"
(struct H [x: i32])
(defn main [] -> i32
  (let [p: H (H 10)]
    (let [v: i32 (field (do 1 p) x)]
      (+ v (field p x)))))
"#,
            ),
            (
                "match-base",
                r#"
(enum Pick A B)
(struct H [x: i32])
(defn main [] -> i32
  (let [p: H (H 10)]
    (let [v: i32 (field (match (A) (A p) (B p)) x)]
      (+ v (field p x)))))
"#,
            ),
        ];
        for (label, src) in cases {
            match check_src(src).expect_err(label) {
                TypeError::UseAfterMove(name, span) => {
                    assert!(
                        name == "p1" || name == "p" || name == "h1",
                        "{label}: {name}"
                    );
                    assert!(span.end > span.start, "{label}");
                }
                other => panic!("{label}: expected UseAfterMove, got {other:?}"),
            }
        }

        let ok_cases = [
            r#"
(struct H [x: i32, b: (Box i32)])
(defn main [] -> i32
  (let [p1: H (H 10 (box 20)), p2: H (H 30 (box 40))]
    (field (if true p1 p2) x)))
"#,
            r#"
(struct H [x: i32])
(defn main [] -> i32
  (let [p: H (H 10)]
    (+ (field p x) (field (borrow p) x))))
"#,
            r#"
(struct H [x: i32])
(defn main [] -> i32
  (let [p: H (H 10)
        r: (Ref H) (borrow p)]
    (field r x)))
"#,
        ];
        for src in ok_cases {
            assert!(check_src(src).is_ok(), "src should typecheck: {src}");
        }
    }

    #[test]
    fn vec_receiver_guard_rejects_later_arg_side_effects() {
        fn expect_borrow_error(label: &str, src: &str, want: &str, local: &str) {
            let err = check_src(src).expect_err(label);
            let (kind, name, span) = match err {
                TypeError::AssignWhileBorrowed(name, span) => ("assign", name, span),
                TypeError::MoveWhileBorrowed(name, span) => ("move", name, span),
                TypeError::BorrowShadowed(name, span) => ("shadow", name, span),
                TypeError::MutateWhileBorrowed(name, span) => ("mutate", name, span),
                other => panic!("{label}: unexpected error {other:?}"),
            };
            assert_eq!(kind, want, "{label}");
            assert_eq!(name, local, "{label}");
            assert!(span.end > span.start, "{label}: empty span");
        }

        let cases = [
            (
                "vget-ref index assign",
                "assign",
                "v",
                r#"
(struct Point [x: i32])
(defn main [] -> i32
  (let [v: (Vec Point) (vec Point)]
    (do (vget-ref v (do (set! v (vec Point)) 0)) 0)))
"#,
            ),
            (
                "vget-ref index move",
                "move",
                "v",
                r#"
(struct Point [x: i32])
(defn main [] -> i32
  (let [v: (Vec Point) (vec Point)]
    (do (vget-ref v (let [w: (Vec Point) v] 0)) 0)))
"#,
            ),
            (
                "vget-ref index shadow",
                "shadow",
                "v",
                r#"
(struct Point [x: i32])
(defn main [] -> i32
  (let [v: (Vec Point) (vec Point)]
    (do (vget-ref v (let [v: (Vec Point) (vec Point)] 0)) 0)))
"#,
            ),
            (
                "vget-ref index nested push",
                "mutate",
                "v",
                r#"
(struct Point [x: i32])
(defn main [] -> i32
  (let [v: (Vec Point) (vec Point)]
    (do (vget-ref v (do (vpush! v (Point 1 2)) 0)) 0)))
"#,
            ),
            (
                "vpush value assign",
                "assign",
                "v",
                r#"
(defn main [] -> i32
  (let [v: (Vec i32) (vec i32)]
    (do (vpush! v (do (set! v (vec i32)) 5)) 0)))
"#,
            ),
            (
                "vpush value move",
                "move",
                "v",
                r#"
(defn take [v: (Vec i32)] -> i32 (vlen v))
(defn main [] -> i32
  (let [v: (Vec i32) (vec i32)]
    (do (vpush! v (take v)) 0)))
"#,
            ),
            (
                "vpush value shadow",
                "shadow",
                "v",
                r#"
(defn main [] -> i32
  (let [v: (Vec i32) (vec i32)]
    (do (vpush! v (let [v: (Vec i32) (vec i32)] 5)) 0)))
"#,
            ),
            (
                "vpush value nested push",
                "mutate",
                "v",
                r#"
(defn main [] -> i32
  (let [v: (Vec i32) (vec i32)]
    (do (vpush! v (do (vpush! v 1) 5)) 0)))
"#,
            ),
            (
                "vpush value nested pop",
                "mutate",
                "v",
                r#"
(defn main [] -> i32
  (let [v: (Vec i32) (vec i32)]
    (do (vpush! v (vpop! v)) 0)))
"#,
            ),
            (
                "vget index assign",
                "assign",
                "v",
                r#"
(defn main [] -> i32
  (let [v: (Vec i32) (vec i32)]
    (vget v (do (set! v (vec i32)) 0))))
"#,
            ),
            (
                "vget index move",
                "move",
                "v",
                r#"
(defn take [v: (Vec i32)] -> i32 (vlen v))
(defn main [] -> i32
  (let [v: (Vec i32) (vec i32)]
    (vget v (take v))))
"#,
            ),
            (
                "vget index shadow",
                "shadow",
                "v",
                r#"
(defn main [] -> i32
  (let [v: (Vec i32) (vec i32)]
    (vget v (let [v: (Vec i32) (vec i32)] 0))))
"#,
            ),
            (
                "vget index nested push",
                "mutate",
                "v",
                r#"
(defn main [] -> i32
  (let [v: (Vec i32) (vec i32)]
    (vget v (do (vpush! v 1) 0))))
"#,
            ),
            (
                "field receiver assign root",
                "assign",
                "h",
                r#"
(struct H [v: (Vec i32), n: i32])
(defn main [] -> i32
  (let [h: H (H (vec i32) 1)]
    (do (vpush! (field h v) (do (set! h (H (vec i32) 2)) 5)) 0)))
"#,
            ),
            (
                "field receiver move root",
                "move",
                "h",
                r#"
(struct H [v: (Vec i32)])
(defn main [] -> i32
  (let [h: H (H (vec i32))]
    (do (vpush! (field h v) (let [x: H h] 5)) 0)))
"#,
            ),
            (
                "field receiver shadow root",
                "shadow",
                "h",
                r#"
(struct H [v: (Vec i32)])
(defn main [] -> i32
  (let [h: H (H (vec i32))]
    (do (vpush! (field h v) (let [h: H (H (vec i32))] 5)) 0)))
"#,
            ),
            (
                "field receiver nested push",
                "mutate",
                "h",
                r#"
(struct H [v: (Vec i32)])
(defn main [] -> i32
  (let [h: H (H (vec i32))]
    (do (vpush! (field h v) (do (vpush! (field h v) 1) 5)) 0)))
"#,
            ),
        ];
        for (label, want, local, src) in cases {
            expect_borrow_error(label, src, want, local);
        }

        let ok_cases = [
            r#"
(struct Point [x: i32, y: i32])
(defn main [] -> i32
  (let [v: (Vec Point) (vec Point)]
    (do
      (vpush! v (Point 1 2))
      (vpush! v (Point (field (vget-ref v 0) x) 3))
      (let [r: (Ref Point) (vget-ref v 1)]
        (+ (field r x) (field r y))))))
"#,
            r#"
(struct Point [x: i32])
(defn main [] -> i32
  (let [v: (Vec Point) (vec Point)]
    (do
      (vpush! v (Point 0))
      (field (vget-ref v (field (vget-ref v 0) x)) x))))
"#,
            r#"
(struct H [v: (Vec i32), n: i32])
(defn main [] -> i32
  (let [h: H (H (vec i32) 4)]
    (do
      (vpush! (field h v) (do (vlen (field h v)) 7))
      (+ (field h n) (vlen (field h v))))))
"#,
            r#"
(defn main [] -> i32
  (let [v: (Vec i32) (vec i32)]
    (do
      (vpush! v 1)
      (vget v (do (vlen v) 0)))))
"#,
        ];
        for src in ok_cases {
            assert!(check_src(src).is_ok(), "src should typecheck: {src}");
        }
    }

    #[test]
    fn rc_deref_copies_borrows_and_releases_tokens() {
        let ok = r#"
(struct Point [x: i32])
(struct Holder [r: (Rc i32), p: (Rc Point)])

(defn main [] -> i32
  (let [a: (Rc i32) (rc 1)
        b: (Rc str) (rc "hi")
        c: (Rc (Rc i32)) (rc (rc 2))
        n: (Rc i64) (rc 3i64)
        f: (Rc f32) (rc 1.0f32)
        d: (Rc f64) (rc 2.0)
        t: (Rc bool) (rc true)
        w: (Weak i32) (downgrade a)
        h: Holder (Holder (rc 9) (rc (Point 4)))
        rp: (Rc Point) (rc (Point 5))]
    (do
      (let [s: str (rc-deref b)
            g: (Rc i32) (rc-deref c)]
        (if (= (rc-deref n) 3i64) (rc-deref a) 0))
      (rc-deref f)
      (rc-deref d)
      (rc-deref t)
      (rc-deref (rc 4))
      (rc-deref (rc "tmp"))
      (rc-deref (upgrade w))
      (rc-deref (field h r))
      (field (rc-deref rp) x)
      (let [pr: (Ref Point) (rc-deref rp)]
        (field pr x))
      (set! rp (rc (Point 6)))
      (field (rc-deref rp) x))))
"#;
        let res = check_src(ok);
        assert!(res.is_ok(), "rc-deref valid uses should typecheck: {res:?}");
    }

    #[test]
    fn rc_deref_rejects_invalid_operands_and_live_borrows() {
        let non_rc = r#"
(defn main [] -> i32
  (rc-deref 1))
"#;
        match check_src(non_rc).expect_err("non-Rc operand should fail") {
            TypeError::BadOperand { op, ty, .. } => {
                assert_eq!(op, "rc-deref");
                assert_eq!(ty, Type::I32);
            }
            other => panic!("expected BadOperand, got {other:?}"),
        }

        let named_temp = r#"
(struct Point [x: i32])
(defn main [] -> i32
  (rc-deref (rc (Point 1))))
"#;
        assert!(
            matches!(
                check_src(named_temp).expect_err("named temporary should fail"),
                TypeError::RcDerefTemporary(_)
            ),
            "expected RcDerefTemporary"
        );

        let named_field = r#"
(struct Point [x: i32])
(struct Holder [p: (Rc Point)])
(defn main [] -> i32
  (let [h: Holder (Holder (rc (Point 1)))]
    (field (rc-deref (field h p)) x)))
"#;
        assert!(
            matches!(
                check_src(named_field).expect_err("named field place should fail"),
                TypeError::RcDerefTemporary(_)
            ),
            "expected RcDerefTemporary for non-Var named payload"
        );

        let box_payload = r#"
(defn main [] -> i32
  (let [r: (Rc (Box i32)) (rc (box 1))]
    (do (unbox (rc-deref r)) 0)))
"#;
        match check_src(box_payload).expect_err("Box payload should fail") {
            TypeError::RcDerefMovePayload(ty, _) => {
                assert_eq!(ty, Type::Box(Box::new(Type::I32)))
            }
            other => panic!("expected RcDerefMovePayload, got {other:?}"),
        }

        let vec_payload = r#"
(defn main [] -> i32
  (let [r: (Rc (Vec i32)) (rc (vec i32))]
    (vlen (rc-deref r))))
"#;
        match check_src(vec_payload).expect_err("Vec payload should fail") {
            TypeError::RcDerefMovePayload(ty, _) => assert_eq!(
                ty,
                Type::Vec {
                    elem: Box::new(Type::I32)
                }
            ),
            other => panic!("expected RcDerefMovePayload, got {other:?}"),
        }

        let move_field = r#"
(struct Holder [b: (Box i32)])
(defn main [] -> i32
  (let [r: (Rc Holder) (rc (Holder (box 1)))]
    (unbox (field (rc-deref r) b))))
"#;
        assert!(
            matches!(
                check_src(move_field).expect_err("move field out of Ref should fail"),
                TypeError::MoveOutOfRef(_)
            ),
            "expected MoveOutOfRef"
        );

        let assign_while_borrowed = r#"
(struct Point [x: i32])
(defn main [] -> i32
  (let [r: (Rc Point) (rc (Point 1))
        q: (Ref Point) (rc-deref r)]
    (do
      (set! r (rc (Point 2)))
      (field q x))))
"#;
        match check_src(assign_while_borrowed).expect_err("assign while borrowed") {
            TypeError::AssignWhileBorrowed(name, _) => assert_eq!(name, "r"),
            other => panic!("expected AssignWhileBorrowed, got {other:?}"),
        }

        let shadow_while_borrowed = r#"
(struct Point [x: i32])
(defn main [] -> i32
  (let [r: (Rc Point) (rc (Point 1))]
    (let [q: (Ref Point) (rc-deref r)]
      (let [r: (Rc Point) (rc (Point 2))]
        (field q x)))))
"#;
        match check_src(shadow_while_borrowed).expect_err("shadow while borrowed") {
            TypeError::BorrowShadowed(name, _) => assert_eq!(name, "r"),
            other => panic!("expected BorrowShadowed, got {other:?}"),
        }
    }

    #[test]
    fn set_field_allows_mutation_and_guards_value() {
        let ok = r#"
(struct Point [x: i32, y: i32])
(struct Holder [s: str, r: (Rc i32), b: (Box i32), v: (Vec i32)])
(struct Other [n: i32])

(defn bump [p: Point] -> i32
  (do
    (set-field! p x (+ (field p x) 1))
    (field p x)))

(defn main [] -> i32
  (let [p: Point (Point 1 2)
        r: (Rc Point) (rc (Point 3 4))
        h: Holder (Holder "a" (rc 5) (box 6) (vec i32))
        v: (Vec i32) (vec i32)
        o: Other (Other 0)
        q: Other (Other 0)]
    (do
      (set-field! p x (field p y))
      (set-field! p y (rc-deref (rc 7)))
      (set-field! p x (field (rc-deref r) x))
      (set-field! h s (str-concat (field h s) "!"))
      (set-field! h r (rc 8))
      (set-field! h b (box 9))
      (set-field! h v v)
      (set-field! o n (do (set-field! q n 1) 2))
      (let [i: i32 0]
        (while (< i 3)
          (do
            (set-field! p x (+ (field p x) 1))
            (set! i (+ i 1)))))
      (bump p))))
"#;
        assert!(
            check_src(ok).is_ok(),
            "valid set-field! mutations should typecheck"
        );
    }

    #[test]
    fn set_field_rejects_invalid_targets_and_value_side_effects() {
        fn expect_err(src: &str, label: &str) -> TypeError {
            check_src(src).expect_err(label)
        }

        let temp = r#"
(struct Point [x: i32])
(defn make [] -> Point (Point 2))
(defn main [] -> i32
  (let [p: Point (Point 1)]
    (do
      (set-field! (Point 2) x 3)
      (set-field! (make) x 3)
      (field p x))))
"#;
        assert!(matches!(
            expect_err(temp, "temporary base should fail"),
            TypeError::SetFieldTemporary(_)
        ));

        let ref_local = r#"
(struct Point [x: i32])
(defn main [] -> i32
  (let [p: Point (Point 1)
        r: (Ref Point) (borrow p)]
    (do
      (set-field! r x 5)
      (field p x))))
"#;
        match expect_err(ref_local, "Ref local target should fail") {
            TypeError::SetFieldTarget(ty, _) => {
                assert_eq!(ty, Type::Ref(Box::new(Type::Named("Point".into()))))
            }
            other => panic!("expected SetFieldTarget, got {other:?}"),
        }

        let ref_chain = r#"
(struct Point [x: i32, y: i32])
(defn main [] -> i32
  (let [p: Point (Point 1 2)
        r: (Ref Point) (borrow p)]
    (do
      (set-field! (field r x) y 5)
      (field p x))))
"#;
        match expect_err(ref_chain, "Ref field-chain target should fail") {
            TypeError::SetFieldTarget(ty, _) => {
                assert_eq!(ty, Type::Ref(Box::new(Type::Named("Point".into()))))
            }
            other => panic!("expected SetFieldTarget, got {other:?}"),
        }

        let borrow_temp = r#"
(struct Point [x: i32, y: i32])
(defn main [] -> i32
  (let [p: Point (Point 1 2)]
    (do
      (set-field! (field (borrow p) x) y 5)
      (field p x))))
"#;
        assert!(matches!(
            expect_err(borrow_temp, "borrow field base should fail"),
            TypeError::SetFieldTemporary(_)
        ));

        let rc_target = r#"
(struct Point [x: i32])
(defn main [] -> i32
  (let [r: (Rc Point) (rc (Point 1))]
    (do (set-field! r x 5) 0)))
"#;
        match expect_err(rc_target, "Rc target should fail") {
            TypeError::SetFieldTarget(ty, _) => {
                assert_eq!(ty, Type::Rc(Box::new(Type::Named("Point".into()))))
            }
            other => panic!("expected SetFieldTarget, got {other:?}"),
        }

        let scalar_target = r#"
(defn main [] -> i32
  (let [n: i32 1]
    (do (set-field! n x 5) 0)))
"#;
        match expect_err(scalar_target, "scalar target should fail") {
            TypeError::SetFieldTarget(ty, _) => assert_eq!(ty, Type::I32),
            other => panic!("expected SetFieldTarget, got {other:?}"),
        }

        let enum_target = r#"
(enum E A)
(defn main [] -> i32
  (let [e: E (A)]
    (do (set-field! e x 5) 0)))
"#;
        match expect_err(enum_target, "enum target should fail") {
            TypeError::SetFieldTarget(ty, _) => {
                assert_eq!(ty, Type::Named("E".into()))
            }
            other => panic!("expected SetFieldTarget, got {other:?}"),
        }

        let moved_root = r#"
(struct Point [x: i32])
(defn take [p: Point] -> i32 (field p x))
(defn main [] -> i32
  (let [p: Point (Point 1)]
    (do
      (take p)
      (set-field! p x 2)
      0)))
"#;
        match expect_err(moved_root, "moved root should fail") {
            TypeError::UseAfterMove(name, _) => assert_eq!(name, "p"),
            other => panic!("expected UseAfterMove, got {other:?}"),
        }

        let unknown_field = r#"
(struct Point [x: i32])
(defn main [] -> i32
  (let [p: Point (Point 1)]
    (do (set-field! p z 5) 0)))
"#;
        match expect_err(unknown_field, "unknown field should fail") {
            TypeError::UnknownField(field, ty, span) => {
                assert_eq!(field, "z");
                assert_eq!(ty, Type::Named("Point".into()));
                assert!(span.end > span.start);
            }
            other => panic!("expected UnknownField, got {other:?}"),
        }

        let mismatch = r#"
(struct Point [x: i32])
(defn main [] -> i32
  (let [p: Point (Point 1)]
    (do (set-field! p x true) 0)))
"#;
        match expect_err(mismatch, "field type mismatch should fail") {
            TypeError::Mismatch {
                expected, found, ..
            } => {
                assert_eq!(expected, Type::I32);
                assert_eq!(found, Type::Bool);
            }
            other => panic!("expected Mismatch, got {other:?}"),
        }

        let borrowed_root = r#"
(struct Point [x: i32])
(defn main [] -> i32
  (let [p: Point (Point 1)
        r: (Ref Point) (borrow p)]
    (do
      (set-field! p x 5)
      (field r x))))
"#;
        match expect_err(borrowed_root, "borrowed root should fail") {
            TypeError::MutateWhileBorrowed(name, _) => assert_eq!(name, "p"),
            other => panic!("expected MutateWhileBorrowed, got {other:?}"),
        }

        let value_set = r#"
(struct Point [x: i32])
(defn main [] -> i32
  (let [p: Point (Point 1)]
    (do (set-field! p x (do (set! p (Point 2)) 3)) 0)))
"#;
        match expect_err(value_set, "value set! root should fail") {
            TypeError::AssignWhileBorrowed(name, _) => assert_eq!(name, "p"),
            other => panic!("expected AssignWhileBorrowed, got {other:?}"),
        }

        let value_move = r#"
(struct Point [x: i32])
(defn main [] -> i32
  (let [p: Point (Point 1)]
    (do (set-field! p x (let [q: Point p] 1)) 0)))
"#;
        match expect_err(value_move, "value move root should fail") {
            TypeError::MoveWhileBorrowed(name, _) => assert_eq!(name, "p"),
            other => panic!("expected MoveWhileBorrowed, got {other:?}"),
        }

        let value_move_field = r#"
(struct Holder [x: i32, b: (Box i32)])
(defn main [] -> i32
  (let [h: Holder (Holder 1 (box 2))]
    (do (set-field! h x (do (unbox (field h b)) 1)) 0)))
"#;
        match expect_err(value_move_field, "value move field should fail") {
            TypeError::MoveWhileBorrowed(name, _) => assert_eq!(name, "h"),
            other => panic!("expected MoveWhileBorrowed, got {other:?}"),
        }

        let value_shadow = r#"
(struct Point [x: i32])
(defn main [] -> i32
  (let [p: Point (Point 1)]
    (do (set-field! p x (let [p: i32 5] p)) 0)))
"#;
        match expect_err(value_shadow, "value shadow root should fail") {
            TypeError::BorrowShadowed(name, _) => assert_eq!(name, "p"),
            other => panic!("expected BorrowShadowed, got {other:?}"),
        }

        let value_nested = r#"
(struct Point [x: i32, y: i32])
(defn main [] -> i32
  (let [p: Point (Point 1 2)]
    (do (set-field! p x (do (set-field! p y 3) 4)) 0)))
"#;
        match expect_err(value_nested, "value nested set-field! should fail") {
            TypeError::MutateWhileBorrowed(name, _) => assert_eq!(name, "p"),
            other => panic!("expected MutateWhileBorrowed, got {other:?}"),
        }

        let value_vec_mutate = r#"
(struct Holder [x: i32, v: (Vec i32)])
(defn main [] -> i32
  (let [h: Holder (Holder 1 (vec i32))]
    (do
      (set-field! h x (do (vpush! (field h v) 1) 2))
      (set-field! h x (do (vpop! (field h v)) 2))
      0)))
"#;
        match expect_err(value_vec_mutate, "value Vec mutation should fail") {
            TypeError::MutateWhileBorrowed(name, _) => assert_eq!(name, "h"),
            other => panic!("expected MutateWhileBorrowed, got {other:?}"),
        }

        let loop_move = r#"
(struct Point [x: i32])
(defn main [] -> i32
  (let [p: Point (Point 0)
        b: (Box i32) (box 1)
        i: i32 0]
    (do
      (while (< i 2)
        (do
          (set-field! p x (do (unbox b) 1))
          (set! i (+ i 1))))
      0)))
"#;
        match expect_err(loop_move, "loop set-field! value move should fail") {
            TypeError::UseAfterMove(name, _) => assert_eq!(name, "b"),
            other => panic!("expected UseAfterMove, got {other:?}"),
        }
    }

    #[test]
    fn mangling_is_injective_and_deterministic() {
        let i32_ty = Type::I32;
        let vec_i32 = Type::Vec {
            elem: Box::new(Type::I32),
        };
        let named_vec = Type::Named("_Vec_i32_".into());

        let mono = mangle_mono("foo-bar", std::slice::from_ref(&i32_ty));
        assert_eq!(mono, mangle_mono("foo-bar", std::slice::from_ref(&i32_ty)));
        assert!(mono.starts_with("__risp_mono_"));
        assert!(mono.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'));

        assert_ne!(
            mangle_mono("foo-bar", std::slice::from_ref(&i32_ty)),
            mangle_mono("foo_bar", std::slice::from_ref(&i32_ty))
        );
        assert_ne!(
            mangle_mono("a-b/f", std::slice::from_ref(&i32_ty)),
            mangle_mono("a_b/f", std::slice::from_ref(&i32_ty))
        );
        assert_ne!(
            mangle_mono("f", &[Type::Named("A-B".into())]),
            mangle_mono("f", &[Type::Named("A_B".into())])
        );
        assert_ne!(
            mangle_mono("f", std::slice::from_ref(&vec_i32)),
            mangle_mono("f", std::slice::from_ref(&named_vec))
        );
        assert_ne!(
            mangle_mono("f", &[i32_ty.clone(), i32_ty.clone()]),
            mangle_mono("f", std::slice::from_ref(&i32_ty))
        );

        let method = mangle_method("Get", &vec_i32, "get");
        assert_eq!(method, mangle_method("Get", &vec_i32, "get"));
        assert!(method.starts_with("__risp_method_"));
        assert_ne!(method, mangle_method("Get", &named_vec, "get"));
        assert_ne!(
            mangle_method("T", &vec_i32, "m"),
            mangle_method("T", &vec_i32, "m_")
        );
    }
}
