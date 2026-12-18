//! Single source of truth for builtin call operators.
//!
//! `typeck` validates operand shapes from this table and `codegen` lowers
//! calls based on its `Lowering` category, so the two sides cannot drift.
//! Parser-recognized special forms live here as well so macro-name collision
//! checks share one list.

/// Accepted argument count for a builtin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arity {
    Exact(usize),
    AtLeast(usize),
}

impl Arity {
    /// Whether `got` arguments satisfy this arity.
    pub fn accepts(self, got: usize) -> bool {
        match self {
            Arity::Exact(n) => got == n,
            Arity::AtLeast(n) => got >= n,
        }
    }

    /// The `expected` value reported in `TypeError::Arity` diagnostics.
    ///
    /// For n-ary builtins this is the minimum, so zero arguments report
    /// `expected 1`, matching the original per-arm diagnostics.
    pub fn expected(self) -> usize {
        match self {
            Arity::Exact(n) | Arity::AtLeast(n) => n,
        }
    }
}

/// Operand/type-check category a builtin requires.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operands {
    /// All arguments same numeric type; result is that type.
    Numeric,
    /// Two same-type operands: numeric or `bool`; result is `bool`.
    OrderedCmp,
    /// Two same-type operands: numeric, `bool`, or `str`; result is `bool`.
    EqualityCmp,
    /// Two `bool` operands; result is `bool`.
    Bool,
    /// One `bool` operand; result is `bool`.
    UnaryBool,
    /// One printable operand (`i32`, `i64`, `f32`, `f64`, `bool`, `str`);
    /// result is `unit`.
    Print,
    /// One printable operand (`i32`, `i64`, `f32`, `f64`, `bool`, `str`);
    /// result is an owned `str`.
    ToStr,
    /// Two `str` operands; result is `str`.
    StrConcat,
    /// One `str` operand; result is `i32`.
    StrLen,
    /// `Array<T>`, `i32` -> `T`.
    ArrayGet,
    /// `Array<T>`, `i32`, `T` -> `unit`.
    ArraySet,
    /// `Array<T>` -> `i32`.
    ArrayLen,
    /// `Box<T>` -> `T`.
    Unbox,
    /// `Vec<T>` receiver (place: `Ref`, rvalue: `Move` owned temp), `T` -> `unit`.
    VecPush,
    /// `Vec<T>` receiver (place: `Ref`, rvalue: `Move` owned temp) -> `T` (ownership transfer).
    VecPop,
    /// `Vec<T>` receiver (place: `Ref`, rvalue: `Move` owned temp), `i32` -> `T`
    /// (copy elements only; rejected for move elements).
    VecGet,
    /// Local `Var` `Vec<Named>` in `Ref` mode, `i32` -> `&Named`.
    VecGetRef,
    /// `Vec<T>` receiver (place: `Ref`, rvalue: `Move` owned temp) -> `i32`.
    VecLen,
    /// Any non-unit/array/ref/weak operand -> `Rc<T>`.
    RcNew,
    /// `Rc<T>` in `Ref` mode -> `Rc<T>`.
    RcClone,
    /// `Rc<T>` in `Ref` mode -> `Weak<T>`.
    RcDowngrade,
    /// `Weak<T>` in `Ref` mode -> `Rc<T>`.
    RcUpgrade,
    /// `Rc<T>` in `Ref` mode -> `bool`.
    RcIsNull,
    /// `(Rc T)` (place or temporary) -> `T` (Copy copy, refcounted retain, or
    /// local `Named` payload borrowed as `&Named`); move payloads are rejected.
    RcDeref,
    /// A `Var` expression checked in `Ref` mode; must be `Named` -> `&Named`.
    Borrow,
}

/// How `codegen` lowers a builtin call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lowering {
    /// LLVM int/float arithmetic (left fold; unary minus and single-arg
    /// identity for `+`/`*` handled in codegen).
    Arith,
    /// Integer/float or `str` comparison producing an `i1`.
    Cmp,
    /// Short-circuiting logical AND.
    And,
    /// Short-circuiting logical OR.
    Or,
    /// Logical NOT.
    Not,
    /// `printf` with a type-appropriate format string.
    Print,
    /// Like `Print`, but appends a newline.
    Println,
    ToStr,
    StrConcat,
    StrLen,
    ArrayGet,
    ArraySet,
    ArrayLen,
    Unbox,
    Borrow,
    VecPush,
    VecPop,
    VecGet,
    VecGetRef,
    VecLen,
    RcNew,
    RcClone,
    RcDowngrade,
    RcUpgrade,
    RcIsNull,
    RcDeref,
}

#[derive(Debug, Clone, Copy)]
pub struct Builtin {
    pub name: &'static str,
    pub arity: Arity,
    pub operands: Operands,
    pub lowering: Lowering,
}

pub const BUILTINS: &[Builtin] = &[
    Builtin {
        name: "+",
        arity: Arity::AtLeast(1),
        operands: Operands::Numeric,
        lowering: Lowering::Arith,
    },
    Builtin {
        name: "-",
        arity: Arity::AtLeast(1),
        operands: Operands::Numeric,
        lowering: Lowering::Arith,
    },
    Builtin {
        name: "*",
        arity: Arity::AtLeast(1),
        operands: Operands::Numeric,
        lowering: Lowering::Arith,
    },
    Builtin {
        name: "/",
        arity: Arity::Exact(2),
        operands: Operands::Numeric,
        lowering: Lowering::Arith,
    },
    Builtin {
        name: "mod",
        arity: Arity::Exact(2),
        operands: Operands::Numeric,
        lowering: Lowering::Arith,
    },
    Builtin {
        name: "<",
        arity: Arity::Exact(2),
        operands: Operands::OrderedCmp,
        lowering: Lowering::Cmp,
    },
    Builtin {
        name: "<=",
        arity: Arity::Exact(2),
        operands: Operands::OrderedCmp,
        lowering: Lowering::Cmp,
    },
    Builtin {
        name: ">",
        arity: Arity::Exact(2),
        operands: Operands::OrderedCmp,
        lowering: Lowering::Cmp,
    },
    Builtin {
        name: ">=",
        arity: Arity::Exact(2),
        operands: Operands::OrderedCmp,
        lowering: Lowering::Cmp,
    },
    Builtin {
        name: "=",
        arity: Arity::Exact(2),
        operands: Operands::EqualityCmp,
        lowering: Lowering::Cmp,
    },
    Builtin {
        name: "!=",
        arity: Arity::Exact(2),
        operands: Operands::EqualityCmp,
        lowering: Lowering::Cmp,
    },
    Builtin {
        name: "and",
        arity: Arity::Exact(2),
        operands: Operands::Bool,
        lowering: Lowering::And,
    },
    Builtin {
        name: "or",
        arity: Arity::Exact(2),
        operands: Operands::Bool,
        lowering: Lowering::Or,
    },
    Builtin {
        name: "not",
        arity: Arity::Exact(1),
        operands: Operands::UnaryBool,
        lowering: Lowering::Not,
    },
    Builtin {
        name: "print",
        arity: Arity::Exact(1),
        operands: Operands::Print,
        lowering: Lowering::Print,
    },
    Builtin {
        name: "println",
        arity: Arity::Exact(1),
        operands: Operands::Print,
        lowering: Lowering::Println,
    },
    Builtin {
        name: "to-str",
        arity: Arity::Exact(1),
        operands: Operands::ToStr,
        lowering: Lowering::ToStr,
    },
    Builtin {
        name: "str-concat",
        arity: Arity::Exact(2),
        operands: Operands::StrConcat,
        lowering: Lowering::StrConcat,
    },
    Builtin {
        name: "str-len",
        arity: Arity::Exact(1),
        operands: Operands::StrLen,
        lowering: Lowering::StrLen,
    },
    Builtin {
        name: "aget",
        arity: Arity::Exact(2),
        operands: Operands::ArrayGet,
        lowering: Lowering::ArrayGet,
    },
    Builtin {
        name: "aset!",
        arity: Arity::Exact(3),
        operands: Operands::ArraySet,
        lowering: Lowering::ArraySet,
    },
    Builtin {
        name: "alen",
        arity: Arity::Exact(1),
        operands: Operands::ArrayLen,
        lowering: Lowering::ArrayLen,
    },
    Builtin {
        name: "unbox",
        arity: Arity::Exact(1),
        operands: Operands::Unbox,
        lowering: Lowering::Unbox,
    },
    Builtin {
        name: "vpush!",
        arity: Arity::Exact(2),
        operands: Operands::VecPush,
        lowering: Lowering::VecPush,
    },
    Builtin {
        name: "vpop!",
        arity: Arity::Exact(1),
        operands: Operands::VecPop,
        lowering: Lowering::VecPop,
    },
    Builtin {
        name: "vget",
        arity: Arity::Exact(2),
        operands: Operands::VecGet,
        lowering: Lowering::VecGet,
    },
    Builtin {
        name: "vget-ref",
        arity: Arity::Exact(2),
        operands: Operands::VecGetRef,
        lowering: Lowering::VecGetRef,
    },
    Builtin {
        name: "vlen",
        arity: Arity::Exact(1),
        operands: Operands::VecLen,
        lowering: Lowering::VecLen,
    },
    Builtin {
        name: "rc",
        arity: Arity::Exact(1),
        operands: Operands::RcNew,
        lowering: Lowering::RcNew,
    },
    Builtin {
        name: "rc-clone",
        arity: Arity::Exact(1),
        operands: Operands::RcClone,
        lowering: Lowering::RcClone,
    },
    Builtin {
        name: "downgrade",
        arity: Arity::Exact(1),
        operands: Operands::RcDowngrade,
        lowering: Lowering::RcDowngrade,
    },
    Builtin {
        name: "upgrade",
        arity: Arity::Exact(1),
        operands: Operands::RcUpgrade,
        lowering: Lowering::RcUpgrade,
    },
    Builtin {
        name: "rc-is-null",
        arity: Arity::Exact(1),
        operands: Operands::RcIsNull,
        lowering: Lowering::RcIsNull,
    },
    Builtin {
        name: "rc-deref",
        arity: Arity::Exact(1),
        operands: Operands::RcDeref,
        lowering: Lowering::RcDeref,
    },
    Builtin {
        name: "borrow",
        arity: Arity::Exact(1),
        operands: Operands::Borrow,
        lowering: Lowering::Borrow,
    },
];

/// Parser-recognized form heads (expression and top-level).
pub const SPECIAL_FORMS: &[&str] = &[
    "if",
    "let",
    "do",
    "as",
    "set!",
    "set-field!",
    "while",
    "loop",
    "break",
    "array",
    "box",
    "vec",
    "field",
    "match",
    "defn",
    "def",
    "struct",
    "enum",
    "extern",
    "trait",
    "impl",
    "defmacro",
    "module",
    "import",
    "reexport",
];

/// Type keywords and type-constructor heads recognized by the parser.
pub const TYPE_KEYWORDS: &[&str] = &[
    "i32", "i64", "f32", "f64", "bool", "str", "unit", "Array", "Vec", "Box", "Rc", "Weak", "Ref",
];

pub fn lookup(name: &str) -> Option<&'static Builtin> {
    BUILTINS.iter().find(|b| b.name == name)
}

pub fn is_builtin(name: &str) -> bool {
    lookup(name).is_some()
}

pub fn is_special_form(name: &str) -> bool {
    SPECIAL_FORMS.contains(&name)
}

pub fn is_type_keyword(name: &str) -> bool {
    TYPE_KEYWORDS.contains(&name)
}

/// Internal prefixes used by codegen/runtime symbols, drop glue, and gensyms.
pub fn is_internal_name(name: &str) -> bool {
    name.starts_with("__") || name.starts_with("risp_")
}

/// True for names that user definitions must not collide with.
pub fn is_reserved_name(name: &str) -> bool {
    is_builtin(name) || is_special_form(name) || is_type_keyword(name) || is_internal_name(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn lookup_known_and_unknown() {
        assert_eq!(lookup("+").unwrap().name, "+");
        assert_eq!(lookup("println").unwrap().arity, Arity::Exact(1));
        assert_eq!(lookup("aget").unwrap().operands, Operands::ArrayGet);
        assert_eq!(lookup("to-str").unwrap().operands, Operands::ToStr);
        assert_eq!(lookup("to-str").unwrap().lowering, Lowering::ToStr);
        assert_eq!(lookup("to-str").unwrap().arity, Arity::Exact(1));
        assert!(lookup("vpush!").is_some());
        assert!(lookup("vpop!").is_some());
        assert!(lookup("vget-ref").is_some());
        assert!(lookup("borrow").is_some());
        assert_eq!(lookup("rc-deref").unwrap().arity, Arity::Exact(1));
        assert_eq!(lookup("rc-deref").unwrap().operands, Operands::RcDeref);
        assert_eq!(lookup("rc-deref").unwrap().lowering, Lowering::RcDeref);
        assert!(lookup("definitely-not-a-builtin").is_none());
        assert!(!is_builtin("if"));
        assert!(!is_builtin("set-field!"));
        assert!(is_special_form("set-field!"));
        assert!(is_builtin("rc-is-null"));
    }

    #[test]
    fn builtin_names_and_special_forms_are_unique_and_disjoint() {
        let mut names = HashSet::new();
        for b in BUILTINS {
            assert!(names.insert(b.name), "duplicate builtin {:?}", b.name);
        }
        let mut specials = HashSet::new();
        for s in SPECIAL_FORMS {
            assert!(specials.insert(*s), "duplicate special form {:?}", s);
        }
        assert!(
            names.is_disjoint(&specials),
            "special forms must not overlap builtin names"
        );
    }

    #[test]
    fn arity_helpers() {
        assert!(Arity::Exact(2).accepts(2));
        assert!(!Arity::Exact(2).accepts(1));
        assert!(!Arity::Exact(2).accepts(3));
        assert!(Arity::AtLeast(1).accepts(1));
        assert!(Arity::AtLeast(1).accepts(4));
        assert!(!Arity::AtLeast(1).accepts(0));
        assert_eq!(Arity::Exact(2).expected(), 2);
        assert_eq!(Arity::AtLeast(1).expected(), 1);
    }

    #[test]
    fn special_form_checks() {
        for form in [
            "if",
            "let",
            "do",
            "as",
            "set!",
            "set-field!",
            "while",
            "loop",
            "break",
            "array",
            "box",
            "vec",
            "field",
            "match",
            "defn",
            "def",
            "struct",
            "enum",
            "extern",
            "trait",
            "impl",
            "defmacro",
            "module",
            "import",
            "reexport",
        ] {
            assert!(is_special_form(form), "{form} should be a special form");
        }
        assert!(!is_special_form("+"));
        assert!(!is_special_form("definitely-not-a-form"));
    }
}
