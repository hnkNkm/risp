//! Parser: tokens -> AST.

use crate::ast::*;
use crate::lexer::{FloatSuffix, IntSuffix, Spanned, Token};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ParseError {
    #[error("unexpected end of input")]
    UnexpectedEof,
    #[error("unexpected token {0}")]
    Unexpected(String, usize),
    #[error("unknown type {0:?}")]
    UnknownType(String, usize),
    #[error("expected {expected}, found {found}")]
    Expected {
        expected: &'static str,
        found: String,
        at: usize,
    },
    #[error(
        "unexpected extra payload token {found} after shorthand enum variant {variant:?}; use explicit `Variant: Type` syntax"
    )]
    EnumExtraPayload {
        variant: String,
        found: String,
        at: usize,
    },
    #[error("nesting is too deep (maximum depth {limit})")]
    NestingTooDeep { limit: usize, at: usize },
}

impl ParseError {
    /// Best-effort byte offset for diagnostics. `None` for EOF errors,
    /// where the caller should fall back to "end of file".
    pub fn byte(&self) -> Option<usize> {
        match self {
            ParseError::UnexpectedEof => None,
            ParseError::Unexpected(_, b)
            | ParseError::UnknownType(_, b)
            | ParseError::Expected { at: b, .. }
            | ParseError::EnumExtraPayload { at: b, .. }
            | ParseError::NestingTooDeep { at: b, .. } => Some(*b),
        }
    }
}

const MAX_NESTING_DEPTH: usize = 64;

pub struct Parser<'a> {
    toks: &'a [Spanned],
    pos: usize,
    expr_depth: usize,
    type_depth: usize,
}

impl<'a> Parser<'a> {
    pub fn new(toks: &'a [Spanned]) -> Self {
        Self {
            toks,
            pos: 0,
            expr_depth: 0,
            type_depth: 0,
        }
    }

    fn nesting_error(&self) -> ParseError {
        let at = self
            .peek()
            .map(|s| s.span.start)
            .or_else(|| self.toks.last().map(|s| s.span.end))
            .unwrap_or(0);
        ParseError::NestingTooDeep {
            limit: MAX_NESTING_DEPTH,
            at,
        }
    }

    fn peek(&self) -> Option<&Spanned> {
        self.toks.get(self.pos)
    }

    fn bump(&mut self) -> Option<&Spanned> {
        let t = self.toks.get(self.pos);
        if t.is_some() {
            self.pos += 1;
        }
        t
    }

    fn eat(&mut self, expected: &Token) -> Result<&Spanned, ParseError> {
        let pos_at = self.peek().map(|s| s.span.start).unwrap_or(0);
        let tok = self.peek().ok_or(ParseError::UnexpectedEof)?;
        if std::mem::discriminant(&tok.tok) == std::mem::discriminant(expected) {
            Ok(self.bump().unwrap())
        } else {
            Err(ParseError::Expected {
                expected: token_name(expected),
                found: format!("{:?}", tok.tok),
                at: pos_at,
            })
        }
    }

    pub fn parse_program(&mut self) -> Result<Program, ParseError> {
        let mut items = Vec::new();
        while self.peek().is_some() {
            items.push(self.parse_toplevel()?);
        }
        Ok(Program { items })
    }

    fn parse_toplevel(&mut self) -> Result<TopLevel, ParseError> {
        let lparen = self.eat(&Token::LParen)?;
        let start = lparen.span.start;
        let head = self.bump().ok_or(ParseError::UnexpectedEof)?;
        let head_name = match &head.tok {
            Token::Ident(s) => s.clone(),
            other => {
                return Err(ParseError::Unexpected(
                    format!("{:?}", other),
                    head.span.start,
                ));
            }
        };
        match head_name.as_str() {
            "defn" => self.parse_defn_body(start),
            "def" => {
                let c = self.parse_def_body(start)?;
                Ok(TopLevel::Const(c))
            }
            "struct" => {
                let s = self.parse_struct_body(start)?;
                Ok(TopLevel::Struct(s))
            }
            "enum" => {
                let e = self.parse_enum_body(start)?;
                Ok(TopLevel::Enum(e))
            }
            "extern" => {
                let e = self.parse_extern_body(start)?;
                Ok(TopLevel::Extern(e))
            }
            "trait" => {
                let t = self.parse_trait_body(start)?;
                Ok(TopLevel::Trait(t))
            }
            "impl" => {
                let i = self.parse_impl_body(start)?;
                Ok(TopLevel::Impl(i))
            }
            "defmacro" => {
                let m = self.parse_defmacro_body(start)?;
                Ok(TopLevel::DefMacro(m))
            }
            "module" => {
                let name_tok = self.bump().ok_or(ParseError::UnexpectedEof)?;
                let name = match &name_tok.tok {
                    Token::Ident(s) => s.clone(),
                    other => {
                        return Err(ParseError::Expected {
                            expected: "module name",
                            found: format!("{other:?}"),
                            at: name_tok.span.start,
                        });
                    }
                };
                let end = self.eat(&Token::RParen)?.span.end;
                Ok(TopLevel::Module {
                    name,
                    span: Span::new(start, end),
                })
            }
            "import" => {
                let name_tok = self.bump().ok_or(ParseError::UnexpectedEof)?;
                let name = match &name_tok.tok {
                    Token::Ident(s) => s.clone(),
                    other => {
                        return Err(ParseError::Expected {
                            expected: "import name",
                            found: format!("{other:?}"),
                            at: name_tok.span.start,
                        });
                    }
                };
                let end = self.eat(&Token::RParen)?.span.end;
                Ok(TopLevel::Import {
                    name,
                    span: Span::new(start, end),
                })
            }
            "reexport" => {
                let target_tok = self.bump().ok_or(ParseError::UnexpectedEof)?;
                let target = match &target_tok.tok {
                    Token::Ident(s) => s.clone(),
                    other => {
                        return Err(ParseError::Expected {
                            expected: "re-export target",
                            found: format!("{other:?}"),
                            at: target_tok.span.start,
                        });
                    }
                };
                let mut alias = None;
                if matches!(self.peek().map(|s| &s.tok), Some(Token::Ident(s)) if s == "as") {
                    self.bump();
                    let alias_tok = self.bump().ok_or(ParseError::UnexpectedEof)?;
                    let name = match &alias_tok.tok {
                        Token::Ident(s) => s.clone(),
                        other => {
                            return Err(ParseError::Expected {
                                expected: "re-export alias",
                                found: format!("{other:?}"),
                                at: alias_tok.span.start,
                            });
                        }
                    };
                    alias = Some(name);
                }
                let end = self.eat(&Token::RParen)?.span.end;
                Ok(TopLevel::Reexport {
                    target,
                    alias,
                    span: Span::new(start, end),
                })
            }
            other => Err(ParseError::Unexpected(
                format!("top-level form {:?}", other),
                head.span.start,
            )),
        }
    }

    /// `defmacro name [a b c] template)` — LParen + "defmacro" already consumed.
    /// Params are bare idents (no type annotations).
    fn parse_defmacro_body(&mut self, start: usize) -> Result<MacroDef, ParseError> {
        let name_tok = self.bump().ok_or(ParseError::UnexpectedEof)?;
        let name = match &name_tok.tok {
            Token::Ident(s) => s.clone(),
            other => {
                return Err(ParseError::Unexpected(
                    format!("{:?}", other),
                    name_tok.span.start,
                ));
            }
        };

        self.eat(&Token::LBracket)?;
        let mut params = Vec::new();
        loop {
            if matches!(self.peek().map(|s| &s.tok), Some(Token::RBracket)) {
                break;
            }
            let p_tok = self.bump().ok_or(ParseError::UnexpectedEof)?;
            let pname = match &p_tok.tok {
                Token::Ident(s) => s.clone(),
                other => {
                    return Err(ParseError::Unexpected(
                        format!("{:?}", other),
                        p_tok.span.start,
                    ));
                }
            };
            params.push(pname);
            if matches!(self.peek().map(|s| &s.tok), Some(Token::Comma)) {
                self.bump();
            }
        }
        self.eat(&Token::RBracket)?;

        let template = self.parse_expr()?;
        let rp = self.eat(&Token::RParen)?;
        Ok(MacroDef {
            name,
            params,
            template,
            span: Span::new(start, rp.span.end),
        })
    }

    /// `trait Name (method [params] -> ret)* )` — LParen + "trait" already consumed
    fn parse_trait_body(&mut self, start: usize) -> Result<TraitDef, ParseError> {
        let name_tok = self.bump().ok_or(ParseError::UnexpectedEof)?;
        let name = match &name_tok.tok {
            Token::Ident(s) => s.clone(),
            other => {
                return Err(ParseError::Unexpected(
                    format!("{:?}", other),
                    name_tok.span.start,
                ));
            }
        };
        let mut methods = Vec::new();
        while !matches!(self.peek().map(|s| &s.tok), Some(Token::RParen)) {
            methods.push(self.parse_method_sig()?);
        }
        let rp = self.eat(&Token::RParen)?;
        Ok(TraitDef {
            name,
            methods,
            span: Span::new(start, rp.span.end),
        })
    }

    /// `(name [params] -> ret)` — method signature without body
    fn parse_method_sig(&mut self) -> Result<MethodSig, ParseError> {
        let lp = self.eat(&Token::LParen)?;
        let start = lp.span.start;
        let name_tok = self.bump().ok_or(ParseError::UnexpectedEof)?;
        let name = match &name_tok.tok {
            Token::Ident(s) => s.clone(),
            other => {
                return Err(ParseError::Unexpected(
                    format!("{:?}", other),
                    name_tok.span.start,
                ));
            }
        };
        let params = self.parse_method_params()?;
        self.eat(&Token::Arrow)?;
        let ret = self.parse_type()?;
        let rp = self.eat(&Token::RParen)?;
        Ok(MethodSig {
            name,
            params,
            ret,
            span: Span::new(start, rp.span.end),
        })
    }

    /// `impl Trait for Type (method [params] -> ret body)* )` — LParen + "impl" consumed
    fn parse_impl_body(&mut self, start: usize) -> Result<ImplBlock, ParseError> {
        let trait_tok = self.bump().ok_or(ParseError::UnexpectedEof)?;
        let trait_name = match &trait_tok.tok {
            Token::Ident(s) => s.clone(),
            other => {
                return Err(ParseError::Unexpected(
                    format!("{:?}", other),
                    trait_tok.span.start,
                ));
            }
        };
        let for_tok = self.bump().ok_or(ParseError::UnexpectedEof)?;
        match &for_tok.tok {
            Token::Ident(s) if s == "for" => {}
            other => {
                return Err(ParseError::Expected {
                    expected: "'for'",
                    found: format!("{:?}", other),
                    at: for_tok.span.start,
                });
            }
        }
        let for_ty = self.parse_type()?;
        let mut methods = Vec::new();
        while !matches!(self.peek().map(|s| &s.tok), Some(Token::RParen)) {
            methods.push(self.parse_method_impl()?);
        }
        let rp = self.eat(&Token::RParen)?;
        Ok(ImplBlock {
            trait_name,
            for_ty,
            methods,
            span: Span::new(start, rp.span.end),
        })
    }

    /// `(name [params] -> ret body)` — method with body inside an impl
    fn parse_method_impl(&mut self) -> Result<Function, ParseError> {
        let lp = self.eat(&Token::LParen)?;
        let start = lp.span.start;
        let name_tok = self.bump().ok_or(ParseError::UnexpectedEof)?;
        let name = match &name_tok.tok {
            Token::Ident(s) => s.clone(),
            other => {
                return Err(ParseError::Unexpected(
                    format!("{:?}", other),
                    name_tok.span.start,
                ));
            }
        };
        let params = self.parse_method_params()?;
        self.eat(&Token::Arrow)?;
        let ret = self.parse_type()?;
        let body = self.parse_expr()?;
        let rp = self.eat(&Token::RParen)?;
        Ok(Function {
            name,
            params,
            ret,
            body,
            span: Span::new(start, rp.span.end),
        })
    }

    /// Parameter list for trait/impl methods. `self` may be bare; typeck
    /// requires the first parameter to be the receiver and rejects duplicates.
    fn parse_method_params(&mut self) -> Result<Vec<Param>, ParseError> {
        self.eat(&Token::LBracket)?;
        let mut params = Vec::new();
        loop {
            if matches!(self.peek().map(|s| &s.tok), Some(Token::RBracket)) {
                break;
            }
            if self.peek_bare_self() {
                let name_tok = self.bump().unwrap();
                let start = name_tok.span.start;
                let end = name_tok.span.end;
                // Placeholder type; typeck fills from `impl … for T`.
                params.push(Param {
                    name: "self".into(),
                    ty: Type::Unit,
                    span: Span::new(start, end),
                });
            } else {
                params.push(self.parse_param()?);
            }
            if matches!(self.peek().map(|s| &s.tok), Some(Token::Comma)) {
                self.bump();
            }
        }
        self.eat(&Token::RBracket)?;
        Ok(params)
    }

    /// `self` not followed by `:` (bare self receiver).
    fn peek_bare_self(&self) -> bool {
        match self.peek().map(|s| &s.tok) {
            Some(Token::Ident(s)) if s == "self" => {
                matches!(
                    self.toks.get(self.pos + 1).map(|s| &s.tok),
                    Some(Token::RBracket) | Some(Token::Comma) | None
                )
            }
            _ => false,
        }
    }

    /// `extern "C" name [params] -> ret)` — LParen + "extern" already consumed
    fn parse_extern_body(&mut self, start: usize) -> Result<ExternFn, ParseError> {
        let abi_tok = self.bump().ok_or(ParseError::UnexpectedEof)?;
        let abi = match &abi_tok.tok {
            Token::Str(s) => s.clone(),
            other => {
                return Err(ParseError::Expected {
                    expected: "ABI string literal (e.g. \"C\")",
                    found: format!("{:?}", other),
                    at: abi_tok.span.start,
                });
            }
        };
        let name_tok = self.bump().ok_or(ParseError::UnexpectedEof)?;
        let name = match &name_tok.tok {
            Token::Ident(s) => s.clone(),
            other => {
                return Err(ParseError::Unexpected(
                    format!("{:?}", other),
                    name_tok.span.start,
                ));
            }
        };
        self.eat(&Token::LBracket)?;
        let mut params = Vec::new();
        loop {
            if matches!(self.peek().map(|s| &s.tok), Some(Token::RBracket)) {
                break;
            }
            params.push(self.parse_param()?);
            if matches!(self.peek().map(|s| &s.tok), Some(Token::Comma)) {
                self.bump();
            }
        }
        self.eat(&Token::RBracket)?;
        self.eat(&Token::Arrow)?;
        let ret = self.parse_type()?;
        let rp = self.eat(&Token::RParen)?;
        Ok(ExternFn {
            abi,
            name,
            params,
            ret,
            span: Span::new(start, rp.span.end),
        })
    }

    /// `struct Name [f: T, ...] )` — LParen + "struct" already consumed
    fn parse_struct_body(&mut self, start: usize) -> Result<StructDef, ParseError> {
        let name_tok = self.bump().ok_or(ParseError::UnexpectedEof)?;
        let name = match &name_tok.tok {
            Token::Ident(s) => s.clone(),
            other => {
                return Err(ParseError::Unexpected(
                    format!("{:?}", other),
                    name_tok.span.start,
                ));
            }
        };
        self.eat(&Token::LBracket)?;
        let mut fields = Vec::new();
        loop {
            if matches!(self.peek().map(|s| &s.tok), Some(Token::RBracket)) {
                break;
            }
            fields.push(self.parse_field_def()?);
            if matches!(self.peek().map(|s| &s.tok), Some(Token::Comma)) {
                self.bump();
            }
        }
        self.eat(&Token::RBracket)?;
        let rp = self.eat(&Token::RParen)?;
        Ok(StructDef {
            name,
            fields,
            span: Span::new(start, rp.span.end),
        })
    }

    fn parse_field_def(&mut self) -> Result<FieldDef, ParseError> {
        let name_tok = self.bump().ok_or(ParseError::UnexpectedEof)?;
        let start = name_tok.span.start;
        let name = match &name_tok.tok {
            Token::Ident(s) => s.clone(),
            other => return Err(ParseError::Unexpected(format!("{:?}", other), start)),
        };
        self.eat(&Token::Colon)?;
        let ty = self.parse_type()?;
        let end = self
            .toks
            .get(self.pos.saturating_sub(1))
            .map(|s| s.span.end)
            .unwrap_or(start);
        Ok(FieldDef {
            name,
            ty,
            span: Span::new(start, end),
        })
    }

    /// `enum Name Variant* )` — LParen + "enum" already consumed
    fn parse_enum_body(&mut self, start: usize) -> Result<EnumDef, ParseError> {
        let name_tok = self.bump().ok_or(ParseError::UnexpectedEof)?;
        let name = match &name_tok.tok {
            Token::Ident(s) => s.clone(),
            other => {
                return Err(ParseError::Unexpected(
                    format!("{:?}", other),
                    name_tok.span.start,
                ));
            }
        };
        let mut variants = Vec::new();
        while !matches!(self.peek().map(|s| &s.tok), Some(Token::RParen)) {
            variants.push(self.parse_variant_def()?);
        }
        let rp = self.eat(&Token::RParen)?;
        Ok(EnumDef {
            name,
            variants,
            span: Span::new(start, rp.span.end),
        })
    }

    fn parse_variant_def(&mut self) -> Result<VariantDef, ParseError> {
        let name_tok = self.bump().ok_or(ParseError::UnexpectedEof)?;
        let start = name_tok.span.start;
        let name = match &name_tok.tok {
            Token::Ident(s) => s.clone(),
            other => return Err(ParseError::Unexpected(format!("{:?}", other), start)),
        };
        // Explicit payload: `Variant: Type`. The type is required after `:`.
        // Legacy shorthand (`Variant T` / `Variant (Box T)`): a payload starts
        // only with a primitive type keyword or `(`; a bare identifier after a
        // variant is always the next unit variant. Bare Named payloads (e.g.
        // `Variant Point`) are therefore not expressible in shorthand; write
        // `Variant: (Box Point)` for a supported Named payload.
        let mut legacy_payload = false;
        let payload = if matches!(self.peek().map(|s| &s.tok), Some(Token::Colon)) {
            self.bump();
            Some(self.parse_type()?)
        } else if self.peek_is_legacy_payload_start() {
            legacy_payload = true;
            Some(self.parse_type()?)
        } else {
            None
        };
        if legacy_payload
            && let Some(tok) = self.peek()
            && let Token::Ident(s) = &tok.tok
            && crate::builtins::is_type_keyword(s)
        {
            return Err(ParseError::EnumExtraPayload {
                variant: name,
                found: s.clone(),
                at: tok.span.start,
            });
        }
        let end = self
            .toks
            .get(self.pos.saturating_sub(1))
            .map(|s| s.span.end)
            .unwrap_or(start);
        Ok(VariantDef {
            name,
            payload,
            span: Span::new(start, end),
        })
    }

    /// Start of a legacy shorthand enum payload (no `:`): a primitive type
    /// keyword or `(`. Bare identifiers are never payload starts here — they
    /// begin the next unit variant. Use explicit `Variant: Type` to annotate a
    /// Named payload (for ADT-valid payloads, wrap it in Box/Rc/Weak).
    fn peek_is_legacy_payload_start(&self) -> bool {
        match self.peek().map(|s| &s.tok) {
            Some(Token::LParen) => true,
            Some(Token::Ident(s)) => matches!(
                s.as_str(),
                "i32" | "i64" | "f32" | "f64" | "bool" | "str" | "unit"
            ),
            _ => false,
        }
    }

    /// `defn name [params] -> ret body)` or
    /// `defn name [T ...] [params] -> ret body)` — LParen + "defn" already consumed.
    ///
    /// Type params use a dedicated first `[]` when a second `[]` follows:
    /// `(defn id [T] [x: T] -> T x)`, `(defn f [T: Show] [x: T] -> unit ...)`.
    /// A single `[]` is always value params: `(defn add [x: i32] -> i32 ...)`.
    fn parse_defn_body(&mut self, start: usize) -> Result<TopLevel, ParseError> {
        let name_tok = self.bump().ok_or(ParseError::UnexpectedEof)?;
        let name = match &name_tok.tok {
            Token::Ident(s) => s.clone(),
            other => {
                return Err(ParseError::Unexpected(
                    format!("{:?}", other),
                    name_tok.span.start,
                ));
            }
        };

        self.eat(&Token::LBracket)?;
        let checkpoint = self.pos;
        let type_params = if let Some(tps) = self.try_parse_type_param_list() {
            self.eat(&Token::RBracket)?;
            if matches!(self.peek().map(|s| &s.tok), Some(Token::LBracket)) {
                Some(tps)
            } else {
                // Ambiguous shape (e.g. `[x: i32]`) but no second `[` — value params.
                self.pos = checkpoint;
                None
            }
        } else {
            self.pos = checkpoint;
            None
        };

        if type_params.is_some() {
            self.eat(&Token::LBracket)?;
        }
        let mut params = Vec::new();
        loop {
            if matches!(self.peek().map(|s| &s.tok), Some(Token::RBracket)) {
                break;
            }
            let p = self.parse_param()?;
            params.push(p);
            if matches!(self.peek().map(|s| &s.tok), Some(Token::Comma)) {
                self.bump();
            }
        }
        self.eat(&Token::RBracket)?;

        self.eat(&Token::Arrow)?;
        let ret = self.parse_type()?;
        let body = self.parse_expr()?;
        let rp = self.eat(&Token::RParen)?;
        let span = Span::new(start, rp.span.end);

        match type_params {
            Some(type_params) if !type_params.is_empty() => {
                Ok(TopLevel::GenericFunction(GenericFunction {
                    name,
                    type_params,
                    params,
                    ret,
                    body,
                    span,
                }))
            }
            _ => Ok(TopLevel::Function(Function {
                name,
                params,
                ret,
                body,
                span,
            })),
        }
    }

    /// Parse `Name` or `Name: TraitName` entries until `]`. Does not consume `]`.
    /// Returns `None` (and restores position) if the list is not type-param shaped.
    fn try_parse_type_param_list(&mut self) -> Option<Vec<(String, Option<String>)>> {
        let checkpoint = self.pos;
        let mut params = Vec::new();
        loop {
            match self.peek().map(|s| &s.tok) {
                Some(Token::RBracket) => break,
                Some(Token::Ident(_)) => {
                    let name_tok = self.bump().unwrap();
                    let name = match &name_tok.tok {
                        Token::Ident(s) => s.clone(),
                        _ => unreachable!(),
                    };
                    let bound = if matches!(self.peek().map(|s| &s.tok), Some(Token::Colon)) {
                        self.bump();
                        match self.peek().map(|s| &s.tok) {
                            Some(Token::Ident(_)) => {
                                let t = self.bump().unwrap();
                                match &t.tok {
                                    Token::Ident(s) => Some(s.clone()),
                                    _ => unreachable!(),
                                }
                            }
                            _ => {
                                self.pos = checkpoint;
                                return None;
                            }
                        }
                    } else {
                        None
                    };
                    params.push((name, bound));
                    if matches!(self.peek().map(|s| &s.tok), Some(Token::Comma)) {
                        self.bump();
                    }
                }
                _ => {
                    self.pos = checkpoint;
                    return None;
                }
            }
        }
        Some(params)
    }

    /// `def name: ty value)` -- LParen + "def" already consumed
    fn parse_def_body(&mut self, start: usize) -> Result<Const, ParseError> {
        let name_tok = self.bump().ok_or(ParseError::UnexpectedEof)?;
        let name = match &name_tok.tok {
            Token::Ident(s) => s.clone(),
            other => {
                return Err(ParseError::Unexpected(
                    format!("{:?}", other),
                    name_tok.span.start,
                ));
            }
        };
        self.eat(&Token::Colon)?;
        let ty = self.parse_type()?;
        let value = self.parse_expr()?;
        let rp = self.eat(&Token::RParen)?;
        Ok(Const {
            name,
            ty,
            value,
            span: Span::new(start, rp.span.end),
        })
    }

    fn parse_param(&mut self) -> Result<Param, ParseError> {
        let name_tok = self.bump().ok_or(ParseError::UnexpectedEof)?;
        let start = name_tok.span.start;
        let name = match &name_tok.tok {
            Token::Ident(s) => s.clone(),
            other => return Err(ParseError::Unexpected(format!("{:?}", other), start)),
        };
        self.eat(&Token::Colon)?;
        let ty = self.parse_type()?;
        let end = self
            .toks
            .get(self.pos.saturating_sub(1))
            .map(|s| s.span.end)
            .unwrap_or(start);
        Ok(Param {
            name,
            ty,
            span: Span::new(start, end),
        })
    }

    fn parse_type(&mut self) -> Result<Type, ParseError> {
        if self.type_depth >= MAX_NESTING_DEPTH {
            return Err(self.nesting_error());
        }
        self.type_depth += 1;
        let result = self.parse_type_inner();
        self.type_depth -= 1;
        result
    }

    fn parse_type_inner(&mut self) -> Result<Type, ParseError> {
        let t = self.peek().ok_or(ParseError::UnexpectedEof)?;
        match &t.tok {
            Token::Ident(_) => {
                let t = self.bump().unwrap();
                match &t.tok {
                    Token::Ident(s) => match s.as_str() {
                        "i32" => Ok(Type::I32),
                        "i64" => Ok(Type::I64),
                        "f32" => Ok(Type::F32),
                        "f64" => Ok(Type::F64),
                        "bool" => Ok(Type::Bool),
                        "str" => Ok(Type::Str),
                        "unit" => Ok(Type::Unit),
                        other => Ok(Type::Named(other.to_string())),
                    },
                    _ => unreachable!(),
                }
            }
            Token::LParen => {
                let lp = self.bump().unwrap();
                let start = lp.span.start;
                let head = self.bump().ok_or(ParseError::UnexpectedEof)?;
                let head_name = match &head.tok {
                    Token::Ident(s) => s.as_str(),
                    other => {
                        return Err(ParseError::Unexpected(
                            format!("{:?}", other),
                            head.span.start,
                        ));
                    }
                };
                match head_name {
                    "Array" => {
                        let elem = self.parse_type()?;
                        let len_tok = self.bump().ok_or(ParseError::UnexpectedEof)?;
                        let len = match &len_tok.tok {
                            Token::Int(v, _) if *v >= 0 && *v <= u32::MAX as i64 => *v as u32,
                            Token::Int(..) => {
                                return Err(ParseError::Expected {
                                    expected: "non-negative array length fitting u32",
                                    found: format!("{:?}", len_tok.tok),
                                    at: len_tok.span.start,
                                });
                            }
                            other => {
                                return Err(ParseError::Expected {
                                    expected: "array length (int literal)",
                                    found: format!("{:?}", other),
                                    at: len_tok.span.start,
                                });
                            }
                        };
                        self.eat(&Token::RParen)?;
                        let _ = start;
                        Ok(Type::Array {
                            elem: Box::new(elem),
                            len,
                        })
                    }
                    "Ref" => {
                        let inner = self.parse_type()?;
                        self.eat(&Token::RParen)?;
                        let _ = start;
                        Ok(Type::Ref(Box::new(inner)))
                    }
                    "Box" => {
                        let inner = self.parse_type()?;
                        self.eat(&Token::RParen)?;
                        let _ = start;
                        Ok(Type::Box(Box::new(inner)))
                    }
                    "Vec" => {
                        let elem = self.parse_type()?;
                        self.eat(&Token::RParen)?;
                        let _ = start;
                        Ok(Type::Vec {
                            elem: Box::new(elem),
                        })
                    }
                    "Rc" => {
                        let inner = self.parse_type()?;
                        self.eat(&Token::RParen)?;
                        let _ = start;
                        Ok(Type::Rc(Box::new(inner)))
                    }
                    "Weak" => {
                        let inner = self.parse_type()?;
                        self.eat(&Token::RParen)?;
                        let _ = start;
                        Ok(Type::Weak(Box::new(inner)))
                    }
                    other => Err(ParseError::UnknownType(other.to_string(), head.span.start)),
                }
            }
            other => Err(ParseError::Unexpected(format!("{:?}", other), t.span.start)),
        }
    }

    fn parse_expr(&mut self) -> Result<Expr, ParseError> {
        if self.expr_depth >= MAX_NESTING_DEPTH {
            return Err(self.nesting_error());
        }
        self.expr_depth += 1;
        let result = self.parse_expr_inner();
        self.expr_depth -= 1;
        result
    }

    fn parse_expr_inner(&mut self) -> Result<Expr, ParseError> {
        let t = self.peek().ok_or(ParseError::UnexpectedEof)?;
        let start = t.span.start;
        match &t.tok {
            Token::Int(v, suf) => {
                let v = *v;
                let kind = suf.map(|s| match s {
                    IntSuffix::I32 => IntKind::I32,
                    IntSuffix::I64 => IntKind::I64,
                });
                let span = Span::new(start, t.span.end);
                self.bump();
                Ok(Expr::new(ExprKind::Lit(Lit::Int(v, kind)), span))
            }
            Token::Float(v, suf) => {
                let v = *v;
                let kind = suf.map(|s| match s {
                    FloatSuffix::F32 => FloatKind::F32,
                    FloatSuffix::F64 => FloatKind::F64,
                });
                let span = Span::new(start, t.span.end);
                self.bump();
                Ok(Expr::new(ExprKind::Lit(Lit::Float(v, kind)), span))
            }
            Token::Bool(b) => {
                let b = *b;
                let span = Span::new(start, t.span.end);
                self.bump();
                Ok(Expr::new(ExprKind::Lit(Lit::Bool(b)), span))
            }
            Token::Str(s) => {
                let s = s.clone();
                let span = Span::new(start, t.span.end);
                self.bump();
                Ok(Expr::new(ExprKind::Lit(Lit::Str(s)), span))
            }
            Token::Ident(name) => {
                let name = name.clone();
                let span = Span::new(start, t.span.end);
                self.bump();
                Ok(Expr::new(ExprKind::Var(name), span))
            }
            Token::LParen => self.parse_compound(),
            other => Err(ParseError::Unexpected(format!("{:?}", other), start)),
        }
    }

    fn parse_compound(&mut self) -> Result<Expr, ParseError> {
        let lp = self.eat(&Token::LParen)?;
        let start = lp.span.start;
        let head = self.peek().ok_or(ParseError::UnexpectedEof)?;
        let head_name = match &head.tok {
            Token::Ident(s) => Some(s.clone()),
            _ => None,
        };
        match head_name.as_deref() {
            Some("if") => {
                self.bump();
                let cond = self.parse_expr()?;
                let then_branch = self.parse_expr()?;
                let else_branch = self.parse_expr()?;
                let rp = self.eat(&Token::RParen)?;
                Ok(Expr::new(
                    ExprKind::If {
                        cond: Box::new(cond),
                        then_branch: Box::new(then_branch),
                        else_branch: Box::new(else_branch),
                    },
                    Span::new(start, rp.span.end),
                ))
            }
            Some("let") => {
                self.bump();
                self.eat(&Token::LBracket)?;
                let mut bindings = Vec::new();
                loop {
                    if matches!(self.peek().map(|s| &s.tok), Some(Token::RBracket)) {
                        break;
                    }
                    let b = self.parse_binding()?;
                    bindings.push(b);
                    if matches!(self.peek().map(|s| &s.tok), Some(Token::Comma)) {
                        self.bump();
                    }
                }
                self.eat(&Token::RBracket)?;
                let body = self.parse_expr()?;
                let rp = self.eat(&Token::RParen)?;
                Ok(Expr::new(
                    ExprKind::Let {
                        bindings,
                        body: Box::new(body),
                    },
                    Span::new(start, rp.span.end),
                ))
            }
            Some("do") => {
                self.bump();
                let mut exprs = Vec::new();
                while !matches!(self.peek().map(|s| &s.tok), Some(Token::RParen)) {
                    exprs.push(self.parse_expr()?);
                }
                let rp = self.eat(&Token::RParen)?;
                Ok(Expr::new(
                    ExprKind::Do(exprs),
                    Span::new(start, rp.span.end),
                ))
            }
            Some("as") => {
                self.bump();
                let ty = self.parse_type()?;
                let expr = self.parse_expr()?;
                let rp = self.eat(&Token::RParen)?;
                Ok(Expr::new(
                    ExprKind::Cast {
                        ty,
                        expr: Box::new(expr),
                    },
                    Span::new(start, rp.span.end),
                ))
            }
            Some("set!") => {
                self.bump();
                let name_tok = self.bump().ok_or(ParseError::UnexpectedEof)?;
                let name = match &name_tok.tok {
                    Token::Ident(s) => s.clone(),
                    other => {
                        return Err(ParseError::Unexpected(
                            format!("{:?}", other),
                            name_tok.span.start,
                        ));
                    }
                };
                let value = self.parse_expr()?;
                let rp = self.eat(&Token::RParen)?;
                Ok(Expr::new(
                    ExprKind::Set {
                        name,
                        value: Box::new(value),
                    },
                    Span::new(start, rp.span.end),
                ))
            }
            Some("set-field!") => {
                self.bump();
                let base = self.parse_expr()?;
                let field_tok = self.bump().ok_or(ParseError::UnexpectedEof)?;
                let field = match &field_tok.tok {
                    Token::Ident(s) => s.clone(),
                    other => {
                        return Err(ParseError::Expected {
                            expected: "field name",
                            found: format!("{:?}", other),
                            at: field_tok.span.start,
                        });
                    }
                };
                let value = self.parse_expr()?;
                let rp = self.eat(&Token::RParen)?;
                Ok(Expr::new(
                    ExprKind::SetField {
                        base: Box::new(base),
                        field,
                        value: Box::new(value),
                    },
                    Span::new(start, rp.span.end),
                ))
            }
            Some("while") => {
                self.bump();
                let cond = self.parse_expr()?;
                let body = self.parse_expr()?;
                let rp = self.eat(&Token::RParen)?;
                Ok(Expr::new(
                    ExprKind::While {
                        cond: Box::new(cond),
                        body: Box::new(body),
                    },
                    Span::new(start, rp.span.end),
                ))
            }
            Some("loop") => {
                self.bump();
                let body = self.parse_expr()?;
                let rp = self.eat(&Token::RParen)?;
                Ok(Expr::new(
                    ExprKind::Loop {
                        body: Box::new(body),
                    },
                    Span::new(start, rp.span.end),
                ))
            }
            Some("break") => {
                self.bump();
                let rp = self.eat(&Token::RParen)?;
                Ok(Expr::new(ExprKind::Break, Span::new(start, rp.span.end)))
            }
            Some("array") => {
                self.bump();
                let elem_ty = self.parse_type()?;
                let mut elems = Vec::new();
                while !matches!(self.peek().map(|s| &s.tok), Some(Token::RParen)) {
                    elems.push(self.parse_expr()?);
                }
                let rp = self.eat(&Token::RParen)?;
                Ok(Expr::new(
                    ExprKind::ArrayLit { elem_ty, elems },
                    Span::new(start, rp.span.end),
                ))
            }
            Some("box") => {
                self.bump();
                let expr = self.parse_expr()?;
                let rp = self.eat(&Token::RParen)?;
                Ok(Expr::new(
                    ExprKind::BoxOf {
                        expr: Box::new(expr),
                    },
                    Span::new(start, rp.span.end),
                ))
            }
            Some("vec") => {
                self.bump();
                let elem_ty = self.parse_type()?;
                let rp = self.eat(&Token::RParen)?;
                Ok(Expr::new(
                    ExprKind::VecNew { elem_ty },
                    Span::new(start, rp.span.end),
                ))
            }
            Some("field") => {
                self.bump();
                let base = self.parse_expr()?;
                let field_tok = self.bump().ok_or(ParseError::UnexpectedEof)?;
                let field = match &field_tok.tok {
                    Token::Ident(s) => s.clone(),
                    other => {
                        return Err(ParseError::Unexpected(
                            format!("{:?}", other),
                            field_tok.span.start,
                        ));
                    }
                };
                let rp = self.eat(&Token::RParen)?;
                Ok(Expr::new(
                    ExprKind::Field {
                        base: Box::new(base),
                        field,
                    },
                    Span::new(start, rp.span.end),
                ))
            }
            Some("match") => {
                self.bump();
                let scrutinee = self.parse_expr()?;
                let mut arms = Vec::new();
                while !matches!(self.peek().map(|s| &s.tok), Some(Token::RParen)) {
                    arms.push(self.parse_match_arm()?);
                }
                let rp = self.eat(&Token::RParen)?;
                Ok(Expr::new(
                    ExprKind::Match {
                        scrutinee: Box::new(scrutinee),
                        arms,
                    },
                    Span::new(start, rp.span.end),
                ))
            }
            Some(_) | None => {
                // generic call: callee must be ident
                let callee_tok = self.bump().ok_or(ParseError::UnexpectedEof)?;
                let callee = match &callee_tok.tok {
                    Token::Ident(s) => s.clone(),
                    other => {
                        return Err(ParseError::Unexpected(
                            format!("{:?}", other),
                            callee_tok.span.start,
                        ));
                    }
                };
                let mut args = Vec::new();
                while !matches!(self.peek().map(|s| &s.tok), Some(Token::RParen)) {
                    args.push(self.parse_expr()?);
                }
                let rp = self.eat(&Token::RParen)?;
                Ok(Expr::new(
                    ExprKind::Call { callee, args },
                    Span::new(start, rp.span.end),
                ))
            }
        }
    }

    fn parse_binding(&mut self) -> Result<Binding, ParseError> {
        let name_tok = self.bump().ok_or(ParseError::UnexpectedEof)?;
        let start = name_tok.span.start;
        let name = match &name_tok.tok {
            Token::Ident(s) => s.clone(),
            other => return Err(ParseError::Unexpected(format!("{:?}", other), start)),
        };
        self.eat(&Token::Colon)?;
        let ty = self.parse_type()?;
        let value = self.parse_expr()?;
        let end = value.span.end;
        Ok(Binding {
            name,
            ty,
            value,
            span: Span::new(start, end),
        })
    }

    /// `(Variant body)` or `(Variant binding body)`
    fn parse_match_arm(&mut self) -> Result<MatchArm, ParseError> {
        let lp = self.eat(&Token::LParen)?;
        let start = lp.span.start;
        let var_tok = self.bump().ok_or(ParseError::UnexpectedEof)?;
        let variant = match &var_tok.tok {
            Token::Ident(s) => s.clone(),
            other => {
                return Err(ParseError::Unexpected(
                    format!("{:?}", other),
                    var_tok.span.start,
                ));
            }
        };

        let (binding, body) = match self.peek().map(|s| &s.tok) {
            Some(Token::RParen) => {
                return Err(ParseError::Expected {
                    expected: "match arm body",
                    found: "')'".into(),
                    at: self.peek().map(|s| s.span.start).unwrap_or(start),
                });
            }
            Some(Token::Ident(_)) => {
                let id_tok = self.bump().unwrap();
                let id_start = id_tok.span.start;
                let id_end = id_tok.span.end;
                let id = match &id_tok.tok {
                    Token::Ident(s) => s.clone(),
                    _ => unreachable!(),
                };
                if matches!(self.peek().map(|s| &s.tok), Some(Token::RParen)) {
                    (
                        None,
                        Expr::new(ExprKind::Var(id), Span::new(id_start, id_end)),
                    )
                } else {
                    let body = self.parse_expr()?;
                    (Some(id), body)
                }
            }
            _ => (None, self.parse_expr()?),
        };

        let rp = self.eat(&Token::RParen)?;
        Ok(MatchArm {
            variant,
            binding,
            body,
            span: Span::new(start, rp.span.end),
        })
    }
}

fn token_name(t: &Token) -> &'static str {
    match t {
        Token::LParen => "'('",
        Token::RParen => "')'",
        Token::LBracket => "'['",
        Token::RBracket => "']'",
        Token::Colon => "':'",
        Token::Comma => "','",
        Token::Arrow => "'->'",
        Token::Ident(_) => "identifier",
        Token::Int(..) => "int literal",
        Token::Float(..) => "float literal",
        Token::Str(_) => "string literal",
        Token::Bool(_) => "boolean",
    }
}

/// Combined lex/parse error so callers can match on either stage.
#[derive(Debug, Error)]
pub enum FrontendError {
    #[error(transparent)]
    Lex(#[from] crate::lexer::LexError),
    #[error(transparent)]
    Parse(#[from] ParseError),
}

pub fn parse(src: &str) -> Result<Program, FrontendError> {
    let toks = crate::lexer::lex(src)?;
    let mut p = Parser::new(&toks);
    Ok(p.parse_program()?)
}

/// Parse a single expression (for REPL evaluation).
pub fn parse_expr_src(src: &str) -> Result<Expr, FrontendError> {
    let toks = crate::lexer::lex(src)?;
    let mut p = Parser::new(&toks);
    let expr = p.parse_expr()?;
    if let Some(extra) = p.peek() {
        return Err(ParseError::Unexpected(format!("{:?}", extra.tok), extra.span.start).into());
    }
    Ok(expr)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_hello() {
        let src = r#"
        (defn main [] -> i32
          (do
            (println "hi")
            0))
        "#;
        let prog = parse(src).unwrap();
        assert_eq!(prog.items.len(), 1);
    }

    #[test]
    fn parse_add() {
        let src = "(defn add [x: i32, y: i32] -> i32 (+ x y))";
        let prog = parse(src).unwrap();
        assert_eq!(prog.items.len(), 1);
    }

    #[test]
    fn parse_let_if() {
        let src = "(defn f [n: i32] -> i32 (let [x: i32 (+ n 1)] (if (< x 0) 0 x)))";
        let prog = parse(src).unwrap();
        assert_eq!(prog.items.len(), 1);
    }

    #[test]
    fn parse_trait_impl() {
        let src = r#"
        (trait Show
          (show [self] -> str))
        (impl Show for i32
          (show [self] -> str
            "i32"))
        (defn main [] -> i32
          (do (println (show 1)) 0))
        "#;
        let prog = parse(src).unwrap();
        assert_eq!(prog.items.len(), 3);
        match &prog.items[0] {
            TopLevel::Trait(t) => {
                assert_eq!(t.name, "Show");
                assert_eq!(t.methods.len(), 1);
                assert_eq!(t.methods[0].name, "show");
                assert_eq!(t.methods[0].params[0].name, "self");
            }
            other => panic!("expected Trait, got {other:?}"),
        }
        match &prog.items[1] {
            TopLevel::Impl(i) => {
                assert_eq!(i.trait_name, "Show");
                assert_eq!(i.for_ty, Type::I32);
                assert_eq!(i.methods[0].name, "show");
            }
            other => panic!("expected Impl, got {other:?}"),
        }
    }

    #[test]
    fn parse_generic_defn() {
        let src = r#"
        (defn id [T] [x: T] -> T x)
        (defn print-show [T: Show] [x: T] -> unit (println (show x)))
        (defn add [x: i32, y: i32] -> i32 (+ x y))
        "#;
        let prog = parse(src).unwrap();
        assert_eq!(prog.items.len(), 3);
        match &prog.items[0] {
            TopLevel::GenericFunction(g) => {
                assert_eq!(g.name, "id");
                assert_eq!(g.type_params, vec![("T".into(), None)]);
                assert_eq!(g.params.len(), 1);
                assert_eq!(g.params[0].ty, Type::Named("T".into()));
                assert_eq!(g.ret, Type::Named("T".into()));
            }
            other => panic!("expected GenericFunction, got {other:?}"),
        }
        match &prog.items[1] {
            TopLevel::GenericFunction(g) => {
                assert_eq!(g.name, "print-show");
                assert_eq!(g.type_params, vec![("T".into(), Some("Show".into()))]);
            }
            other => panic!("expected GenericFunction, got {other:?}"),
        }
        match &prog.items[2] {
            TopLevel::Function(f) => assert_eq!(f.name, "add"),
            other => panic!("expected Function, got {other:?}"),
        }
    }

    #[test]
    fn parse_module_import() {
        let src = r#"
        (module math)
        (import util)
        (defn add [x: i32, y: i32] -> i32 (+ x y))
        "#;
        let prog = parse(src).unwrap();
        assert_eq!(prog.items.len(), 3);
        match &prog.items[0] {
            TopLevel::Module { name, .. } => assert_eq!(name, "math"),
            other => panic!("expected Module, got {other:?}"),
        }
        match &prog.items[1] {
            TopLevel::Import { name, .. } => assert_eq!(name, "util"),
            other => panic!("expected Import, got {other:?}"),
        }
        match &prog.items[2] {
            TopLevel::Function(f) => assert_eq!(f.name, "add"),
            other => panic!("expected Function, got {other:?}"),
        }
    }

    #[test]
    fn parse_reexport_forms() {
        let src = r#"
        (reexport lib)
        (reexport lib/foo)
        (reexport lib/foo as bar)
        (reexport m as x)
        "#;
        let prog = parse(src).unwrap();
        assert_eq!(prog.items.len(), 4);
        match &prog.items[0] {
            TopLevel::Reexport { target, alias, .. } => {
                assert_eq!(target, "lib");
                assert!(alias.is_none());
            }
            other => panic!("expected Reexport, got {other:?}"),
        }
        match &prog.items[1] {
            TopLevel::Reexport { target, alias, .. } => {
                assert_eq!(target, "lib/foo");
                assert!(alias.is_none());
            }
            other => panic!("expected Reexport, got {other:?}"),
        }
        match &prog.items[2] {
            TopLevel::Reexport { target, alias, .. } => {
                assert_eq!(target, "lib/foo");
                assert_eq!(alias.as_deref(), Some("bar"));
            }
            other => panic!("expected Reexport, got {other:?}"),
        }
        // Module alias is parsed and rejected later by resolve.
        match &prog.items[3] {
            TopLevel::Reexport { target, alias, .. } => {
                assert_eq!(target, "m");
                assert_eq!(alias.as_deref(), Some("x"));
            }
            other => panic!("expected Reexport, got {other:?}"),
        }
    }

    #[test]
    fn parse_reexport_rejects_missing_or_extra_tokens() {
        for src in [
            "(reexport)",
            "(reexport lib extra)",
            "(reexport lib/foo as)",
            "(reexport lib/foo as bar extra)",
            "(reexport 42)",
            "(reexport lib/foo as 7)",
        ] {
            assert!(parse(src).is_err(), "should reject {src}");
        }
    }

    #[test]
    fn parse_qualified_call() {
        let src = "(defn main [] -> i32 (math/add 2 3))";
        let prog = parse(src).unwrap();
        match &prog.items[0] {
            TopLevel::Function(f) => match &f.body.kind {
                ExprKind::Call { callee, .. } => assert_eq!(callee, "math/add"),
                other => panic!("expected Call, got {other:?}"),
            },
            other => panic!("expected Function, got {other:?}"),
        }
    }

    fn parse_enum(src: &str) -> EnumDef {
        let prog = parse(src).unwrap();
        match prog.items.into_iter().next().unwrap() {
            TopLevel::Enum(e) => e,
            other => panic!("expected Enum, got {other:?}"),
        }
    }

    fn variant_summary(e: &EnumDef) -> Vec<(&str, Option<&Type>)> {
        e.variants
            .iter()
            .map(|v| (v.name.as_str(), v.payload.as_ref()))
            .collect()
    }

    #[test]
    fn parse_enum_unit_variants() {
        let e = parse_enum("(enum Color Red Green Blue)");
        assert_eq!(
            variant_summary(&e),
            vec![("Red", None), ("Green", None), ("Blue", None)]
        );
    }

    #[test]
    fn parse_enum_legacy_primitive_and_wrapped_payloads() {
        let opt = parse_enum("(enum Opt None Some i32)");
        assert_eq!(
            variant_summary(&opt),
            vec![("None", None), ("Some", Some(&Type::I32))]
        );

        let list = parse_enum("(enum List Nil Cons (Box List))");
        assert_eq!(
            variant_summary(&list),
            vec![
                ("Nil", None),
                (
                    "Cons",
                    Some(&Type::Box(Box::new(Type::Named("List".into()))))
                )
            ]
        );
    }

    #[test]
    fn parse_enum_explicit_payloads() {
        let named = parse_enum("(enum E A: Point B)");
        assert_eq!(
            variant_summary(&named),
            vec![("A", Some(&Type::Named("Point".into()))), ("B", None)]
        );

        let wrapped = parse_enum("(enum E A: (Box Point))");
        assert_eq!(
            variant_summary(&wrapped),
            vec![("A", Some(&Type::Box(Box::new(Type::Named("Point".into())))))]
        );

        let followed_by_unit = parse_enum("(enum E A: i32 B)");
        assert_eq!(
            variant_summary(&followed_by_unit),
            vec![("A", Some(&Type::I32)), ("B", None)]
        );
    }

    #[test]
    fn parse_enum_explicit_payload_requires_type() {
        for src in ["(enum E A:)", "(enum E A: )"] {
            assert!(
                parse(src).is_err(),
                "missing payload type should fail: {src}"
            );
        }
    }

    #[test]
    fn parse_enum_rejects_extra_shorthand_payload() {
        let src = "(enum Shape Circle f64 Rect f64 f64)";
        let err = parse(src).expect_err("extra shorthand payload must fail");
        match &err {
            FrontendError::Parse(ParseError::EnumExtraPayload { variant, found, at }) => {
                assert_eq!(variant, "Rect");
                assert_eq!(found, "f64");
                assert_eq!(*at, src.rfind("f64").unwrap());
            }
            other => panic!("expected EnumExtraPayload, got {other:?}"),
        }
        let msg = err.to_string();
        assert!(msg.contains("Variant: Type"), "message={msg:?}");

        for kw in [
            "i32", "i64", "f32", "f64", "bool", "str", "unit", "Array", "Vec", "Box", "Rc", "Weak",
            "Ref",
        ] {
            let src = format!("(enum E A i32 {kw})");
            let err = parse(&src).expect_err("second type keyword must fail");
            match err {
                FrontendError::Parse(ParseError::EnumExtraPayload { found, at, .. }) => {
                    assert_eq!(found, kw);
                    assert_eq!(at, src.rfind(kw).unwrap());
                }
                other => panic!("{kw}: expected EnumExtraPayload, got {other:?}"),
            }
        }

        let two_units = parse_enum("(enum E A P)");
        assert_eq!(variant_summary(&two_units), vec![("A", None), ("P", None)]);
    }

    fn nested_box_expr(depth: usize) -> String {
        let boxes = depth.saturating_sub(1);
        format!("{}0{}", "(box ".repeat(boxes), ")".repeat(boxes))
    }

    fn nested_box_type(depth: usize) -> String {
        let wrappers = depth.saturating_sub(1);
        format!("{}i32{}", "(Box ".repeat(wrappers), ")".repeat(wrappers))
    }

    #[test]
    fn parser_rejects_excessive_expression_nesting() {
        let allowed = nested_box_expr(MAX_NESTING_DEPTH);
        assert!(
            parse_expr_src(&allowed).is_ok(),
            "expression nesting at limit should parse"
        );

        let rejected = nested_box_expr(MAX_NESTING_DEPTH + 1);
        let err = parse_expr_src(&rejected).expect_err("nesting above limit must fail");
        assert!(err.to_string().contains("nesting is too deep"), "err={err}");
        match err {
            FrontendError::Parse(ParseError::NestingTooDeep { limit, at }) => {
                assert_eq!(limit, MAX_NESTING_DEPTH);
                assert!(at < rejected.len(), "byte offset out of bounds: {at}");
            }
            other => panic!("expected NestingTooDeep, got {other:?}"),
        }

        let prog_src = format!(
            "(defn main [] -> i32 {})",
            nested_box_expr(MAX_NESTING_DEPTH + 1)
        );
        assert!(matches!(
            parse(&prog_src),
            Err(FrontendError::Parse(ParseError::NestingTooDeep { .. }))
        ));
    }

    #[test]
    fn parser_rejects_excessive_type_nesting() {
        let allowed = format!(
            "(defn f [x: {}] -> i32 0)",
            nested_box_type(MAX_NESTING_DEPTH)
        );
        assert!(
            parse(&allowed).is_ok(),
            "type nesting at limit should parse"
        );

        let rejected = format!(
            "(defn f [x: {}] -> i32 0)",
            nested_box_type(MAX_NESTING_DEPTH + 1)
        );
        let err = parse(&rejected).expect_err("type nesting above limit must fail");
        assert!(err.to_string().contains("nesting is too deep"), "err={err}");
        match err {
            FrontendError::Parse(ParseError::NestingTooDeep { limit, at }) => {
                assert_eq!(limit, MAX_NESTING_DEPTH);
                assert!(at < rejected.len(), "byte offset out of bounds: {at}");
            }
            other => panic!("expected NestingTooDeep, got {other:?}"),
        }
    }

    #[test]
    fn parses_set_field_form() {
        let prog = parse("(defn main [] -> i32 (set-field! p x 5))").unwrap();
        let TopLevel::Function(f) = &prog.items[0] else {
            panic!("expected function, got {:?}", prog.items[0]);
        };
        let ExprKind::SetField { base, field, value } = &f.body.kind else {
            panic!("expected set-field!, got {:?}", f.body.kind);
        };
        assert!(matches!(&base.kind, ExprKind::Var(name) if name == "p"));
        assert_eq!(field, "x");
        assert!(matches!(&value.kind, ExprKind::Lit(Lit::Int(5, _))));

        let nested = parse_expr_src("(set-field! (field o inner) y (+ 1 2))").unwrap();
        let ExprKind::SetField { base, field, value } = &nested.kind else {
            panic!("expected set-field!, got {:?}", nested.kind);
        };
        assert!(matches!(&base.kind, ExprKind::Field { field, .. } if field == "inner"));
        assert_eq!(field, "y");
        assert!(matches!(&value.kind, ExprKind::Call { callee, .. } if callee == "+"));
    }

    #[test]
    fn set_field_requires_ident_field_name() {
        let err = parse_expr_src("(set-field! p 5 1)").expect_err("non-ident field must fail");
        match err {
            FrontendError::Parse(ParseError::Expected { expected, at, .. }) => {
                assert_eq!(expected, "field name");
                assert_eq!(at, "(set-field! p ".len());
            }
            other => panic!("expected Expected, got {other:?}"),
        }
    }
}
