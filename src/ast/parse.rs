use std::cell::RefCell;
use std::rc::Rc;

use anyhow::anyhow;

use super::types::*;
use crate::diagnostic::{Error, Span, Warning};
use crate::lexer::{CharEnc, FloatSuf, Kw, Punct, StrEnc, Token, TokenKind, TokenStream};
use crate::types::FxHashMap;

type Result<T> = std::result::Result<T, Error>;

// How deeply constructs may nest: statements, expression operands and
// parentheses, declarators and their derivations. Every stage after the
// parser recurses over what it builds, so this bound is what keeps them all
// within the compiler thread's stack (main.rs).
pub const MAX_NESTING_DEPTH: usize = 16_384;

pub struct Parser {
    tokens: Vec<Token>,
    cursor: usize,
    eof: Span,
    // `#pragma pack` changes by token index (see `TokenStream`)
    pack: Vec<(usize, Option<u64>)>,
    visibility: Vec<(usize, Option<crate::types::Visibility>)>,
    fenv_access: std::iter::Peekable<std::vec::IntoIter<(usize, (bool, Span))>>,
    location_builtins: FxHashMap<usize, crate::lexer::LocationBuiltin>,
    file_fenv_access: bool,
    // nesting levels open at the cursor, bounded by MAX_NESTING_DEPTH
    depth: usize,
    // The lexer hack (6.7.2p3, 6.2.1): one scope stack mirroring the scopes
    // sema will walk, mapping each ordinary identifier to whether it
    // currently names a type (`true`) or an ordinary object/function
    // (`false`). The innermost binding wins, so an ordinary `T` shadows a
    // typedef `T` and vice versa; `false` is recorded explicitly because an
    // absent name and a shadowed name must both read as "not a type".
    scopes: Vec<FxHashMap<String, bool>>,
    // the next `RecordSpec::id`
    next_record: u32,
    // the next `EnumSpec::id`
    next_enum: u32,
    // the next `AtomicSpec::id`
    next_atomic: u32,
    // the next member-declaration `alignas` group id
    next_align_group: u32,
    // the next label-occurrence id (named labels, `goto`s, `&&label`s)
    next_label: u32,
    // GNU asm label from the declarator just parsed, taken by the
    // declaration-list parser that owns the declarator (`None` in any
    // context an asm label cannot appear in)
    pending_asm: Option<String>,
    warnings: Vec<Warning>,
    // the GNU `__extension__` expressions open at the cursor, inside which
    // gcc reports no extension (glibc's `_Complex_I` is one)
    extension: usize,
}

impl Parser {
    pub fn new(stream: TokenStream) -> Self {
        Self {
            tokens: stream.tokens,
            eof: stream.eof,
            pack: stream.pack,
            visibility: stream.visibility,
            fenv_access: stream.fenv_access.into_iter().peekable(),
            location_builtins: stream.location_builtins,
            file_fenv_access: false,
            cursor: 0,
            depth: 0,
            // the predeclared `__builtin_va_list` typedef (see sema)
            scopes: vec![FxHashMap::from_iter([
                (VA_LIST.to_owned(), true),
                (NULLPTR_T.to_owned(), true),
                (INT128_T.to_owned(), true),
                (UINT128_T.to_owned(), true),
            ])],
            next_record: 0,
            next_enum: 0,
            next_atomic: 0,
            next_align_group: 0,
            next_label: 0,
            pending_asm: None,
            warnings: Vec::new(),
            extension: 0,
        }
    }

    pub fn take_warnings(&mut self) -> Vec<Warning> {
        std::mem::take(&mut self.warnings)
    }

    pub fn parse(&mut self) -> Result<TranslationUnit> {
        let Some(first) = self.tokens.first() else {
            return Err(self.error("translation unit requires an external declaration"));
        };
        let mut span = first.span.clone();
        let mut decls = Vec::new();
        while self.peek().is_ok() {
            if let Some((enabled, _)) = self.fenv_pragma() {
                self.file_fenv_access = enabled;
            }
            let decl = self.parse_ext_decl()?;
            span = span.union(&decl.span);
            decls.push(decl);
        }
        Ok(TranslationUnit { decls, span })
    }
}

impl Parser {
    fn visibility_at(&self, pos: usize) -> Option<crate::types::Visibility> {
        match self.visibility.partition_point(|&(at, _)| at <= pos) {
            0 => None,
            n => self.visibility[n - 1].1,
        }
    }

    fn fenv_pragma(&mut self) -> Option<(bool, Span)> {
        let mut setting = None;
        while let Some((at, value)) = self.fenv_access.next_if(|(at, _)| *at <= self.cursor) {
            if at == self.cursor {
                setting = Some(value);
            }
        }
        setting
    }

    fn peek(&self) -> Result<&Token> {
        self.tokens
            .get(self.cursor)
            .ok_or_else(|| self.error("unexpected end of input"))
    }

    /// One-token lookahead past the cursor, for disambiguation (e.g. a cast
    /// `(type)` vs a parenthesised expression). `None` past end of input.
    fn peek2(&self) -> Option<&Token> {
        self.tokens.get(self.cursor + 1)
    }

    /// Is the current token exactly `kind`? (False at end of input.)
    fn at(&self, kind: TokenKind) -> bool {
        matches!(self.peek(), Ok(tok) if tok.kind == kind)
    }

    /// Consume the current token iff it is `kind`, reporting whether it was.
    fn eat(&mut self, kind: TokenKind) -> bool {
        if self.at(kind) {
            self.consume(1);
            true
        } else {
            false
        }
    }

    fn error(&self, msg: &str) -> Error {
        self.tokens
            .get(self.cursor)
            .map(|token| token.span.clone())
            .unwrap_or_else(|| self.eof.clone())
            .into_error(anyhow!("{msg}"))
    }

    fn consume(&mut self, n: usize) {
        self.cursor += n;
    }

    fn error_at(&self, lo: usize, msg: &str) -> Error {
        self.tokens[lo].span.clone().into_error(anyhow!("{msg}"))
    }

    fn push_scope(&mut self) {
        self.scopes.push(FxHashMap::default());
    }

    fn pop_scope(&mut self) {
        debug_assert!(self.scopes.len() > 1, "cannot pop file scope");
        self.scopes.pop();
    }

    /// Record what `name` now denotes in the innermost scope.
    fn bind_name(&mut self, name: &str, is_typedef: bool) {
        self.scopes
            .last_mut()
            .unwrap()
            .insert(name.to_owned(), is_typedef);
    }

    fn is_typedef_name(&self, name: &str) -> bool {
        self.scopes
            .iter()
            .rev()
            .find_map(|scope| scope.get(name))
            .copied()
            .unwrap_or(false)
    }

    /// Is the cursor on a named label (`ident :`)? Labels are their own
    /// namespace, so this holds even when `ident` currently names a type.
    fn at_named_label(&self) -> bool {
        matches!(self.peek().map(|t| &t.kind), Ok(TokenKind::Ident { .. }))
            && matches!(
                self.peek2().map(|t| &t.kind),
                Some(TokenKind::Punct(Punct::Colon))
            )
    }

    /// Whether the cursor (past any GNU `__extension__` prefixes, which
    /// `parse_decl_head` itself consumes) opens a declaration.
    fn at_decl_start(&self) -> bool {
        let mut i = self.cursor;
        while matches!(
            self.tokens.get(i).map(|t| &t.kind),
            Some(TokenKind::Kw(Kw::extension))
        ) {
            i += 1;
        }
        self.tokens
            .get(i)
            .is_some_and(|t| self.is_type_start(&t.kind))
    }

    /// Whether a token can begin a type specifier run: a type keyword, or an
    /// identifier the lexer hack currently reads as a typedef name.
    fn is_type_start(&self, kind: &TokenKind) -> bool {
        match kind {
            TokenKind::Kw(kw) => is_type_kw(kw),
            TokenKind::Ident { value } => {
                self.is_typedef_name(value) || floatn_base(value).is_some()
            }
            _ => false,
        }
    }

    /// Open `n` more nesting levels of `what`. Callers restore `depth` once
    /// the levels close; on an error the whole parse is abandoned anyway.
    fn deepen(&mut self, what: &str, n: usize) -> Result<()> {
        self.depth += n;
        if self.depth > MAX_NESTING_DEPTH {
            return Err(self.error(&format!("{what} nesting exceeds {MAX_NESTING_DEPTH}")));
        }
        Ok(())
    }

    /// Reject not-yet-supported syntax if any starts at the cursor.
    fn reject_tbd_syntax(&self) -> Result<()> {
        Ok(())
    }

    // ----- attributes (6.7.13, GNU `__attribute__`) -------------------------

    fn at_c23_attr_start(&self) -> bool {
        self.at(TokenKind::Punct(Punct::LBracket))
            && matches!(
                self.peek2().map(|t| &t.kind),
                Some(TokenKind::Punct(Punct::LBracket))
            )
    }

    fn at_attr_start(&self) -> bool {
        self.at_c23_attr_start() || self.at(TokenKind::Kw(Kw::attribute))
    }

    /// One or more consecutive attribute-specifier-sequences / GNU
    /// `__attribute__((...))` directives (6.7.13), in whatever position the
    /// caller is parsing. Both spellings are accepted in every language
    /// mode, as gcc and clang accept them as extensions before C23.
    fn parse_attrs(&mut self) -> Result<Vec<Attr>> {
        let mut attrs = Vec::new();
        loop {
            if self.at_c23_attr_start() {
                attrs.extend(self.parse_c23_attr_seq()?);
            } else if self.at(TokenKind::Kw(Kw::attribute)) {
                attrs.extend(self.parse_gnu_attrs()?);
            } else {
                break;
            }
        }
        Ok(attrs)
    }

    fn parse_c23_attr_seq(&mut self) -> Result<Vec<Attr>> {
        self.consume(2); // `[[`
        let mut attrs = Vec::new();
        loop {
            if self.at(TokenKind::Punct(Punct::RBracket))
                && matches!(
                    self.peek2().map(|t| &t.kind),
                    Some(TokenKind::Punct(Punct::RBracket))
                )
            {
                self.consume(2);
                return Ok(attrs);
            }
            if self.eat(TokenKind::Punct(Punct::Comma)) {
                continue;
            }
            let lo = self.cursor;
            let first = self.parse_attr_name()?;
            let (prefix, name) = if self.eat(TokenKind::Punct(Punct::ColonColon)) {
                let name = if matches!(first.as_str(), "gnu" | "__gnu__") {
                    self.parse_gnu_attr_name()?
                } else {
                    self.parse_attr_name()?
                };
                (Some(first), name)
            } else {
                (None, first)
            };
            let name = normalize_attr_name(name);
            let integer_arg = matches!(
                name.as_str(),
                "aligned" | "constructor" | "destructor" | "sentinel" | "vector_size"
            ) && matches!(prefix.as_deref(), Some("gnu" | "__gnu__"));
            let args = if self.at(TokenKind::Punct(Punct::LParen)) {
                if integer_arg {
                    self.parse_integer_attr_args()?
                } else {
                    self.parse_attr_args()?
                }
            } else {
                AttrArgs::None
            };
            let attr = Attr {
                style: AttrStyle::C23,
                prefix,
                name,
                args,
                span: self.spanned(lo),
            };
            check_attr_args(&attr)?;
            attrs.push(attr);
        }
    }

    fn parse_gnu_attrs(&mut self) -> Result<Vec<Attr>> {
        self.consume(1); // `__attribute__`
        self.consume_expect(TokenKind::Punct(Punct::LParen))?;
        self.consume_expect(TokenKind::Punct(Punct::LParen))?;
        let mut attrs = Vec::new();
        loop {
            if self.at(TokenKind::Punct(Punct::RParen)) {
                break;
            }
            let lo = self.cursor;
            let name = normalize_attr_name(self.parse_gnu_attr_name()?);
            let args = if self.at(TokenKind::Punct(Punct::LParen)) {
                if matches!(
                    name.as_str(),
                    "aligned" | "constructor" | "destructor" | "sentinel" | "vector_size"
                ) {
                    self.parse_integer_attr_args()?
                } else {
                    self.parse_attr_args()?
                }
            } else {
                AttrArgs::None
            };
            let attr = Attr {
                style: AttrStyle::Gnu,
                prefix: None,
                name,
                args,
                span: self.spanned(lo),
            };
            check_attr_args(&attr)?;
            attrs.push(attr);
            if !self.eat(TokenKind::Punct(Punct::Comma)) {
                break;
            }
        }
        self.consume_expect(TokenKind::Punct(Punct::RParen))?;
        self.consume_expect(TokenKind::Punct(Punct::RParen))?;
        Ok(attrs)
    }

    fn parse_attr_name(&mut self) -> Result<String> {
        let tok = self.peek()?;
        let value = match &tok.kind {
            TokenKind::Ident { value } => value.clone(),
            // N3220 6.7.12.6: `_Noreturn` is both a keyword and a standard attribute name.
            TokenKind::Kw(Kw::_Noreturn) => "_Noreturn".to_owned(),
            _ => return Err(self.error("expected an attribute name")),
        };
        self.consume(1);
        Ok(value)
    }

    fn parse_gnu_attr_name(&mut self) -> Result<String> {
        let tok = self.peek()?.clone();
        let name = match &tok.kind {
            TokenKind::Ident { value } => value.clone(),
            TokenKind::Kw(kw) => kw.as_ref().to_owned(),
            _ => return Err(self.error("expected an attribute name")),
        };
        self.consume(1);
        Ok(name)
    }

    fn parse_integer_attr_args(&mut self) -> Result<AttrArgs> {
        self.consume_expect(TokenKind::Punct(Punct::LParen))?;
        if self.eat(TokenKind::Punct(Punct::RParen)) {
            return Ok(AttrArgs::Empty);
        }
        // Parse the whole comma-separated list so a wrong argument count
        // reaches sema (which diagnoses it per attribute) instead of
        // failing here on the comma.
        let mut exprs = Vec::new();
        loop {
            exprs.push(self.nested("expression", Self::parse_cond)?);
            if self.eat(TokenKind::Punct(Punct::RParen)) {
                break;
            }
            self.consume_expect(TokenKind::Punct(Punct::Comma))?;
        }
        if exprs.len() == 1 {
            Ok(AttrArgs::Expr(Rc::new(RefCell::new(AttrExpr::Pending(
                exprs.pop().unwrap(),
            )))))
        } else {
            Ok(AttrArgs::Other)
        }
    }

    /// A balanced parenthesised argument clause, kept only as far as the
    /// constraints need: empty, one string literal, or anything else.
    fn parse_attr_args(&mut self) -> Result<AttrArgs> {
        self.consume_expect(TokenKind::Punct(Punct::LParen))?;
        if self.eat(TokenKind::Punct(Punct::RParen)) {
            return Ok(AttrArgs::Empty);
        }
        let mut depth = 1usize;
        let mut kinds: Vec<TokenKind> = Vec::new();
        loop {
            let tok = self.peek()?.clone();
            match &tok.kind {
                TokenKind::Punct(Punct::LParen) => depth += 1,
                TokenKind::Punct(Punct::RParen) => {
                    depth -= 1;
                    if depth == 0 {
                        self.consume(1);
                        break;
                    }
                }
                _ => {}
            }
            kinds.push(tok.kind);
            self.consume(1);
        }
        if kinds.len() == 1 {
            match &kinds[0] {
                TokenKind::Ident { value } => return Ok(AttrArgs::Ident(value.clone())),
                TokenKind::Kw(kw) => return Ok(AttrArgs::Ident(kw.as_ref().to_owned())),
                _ => {}
            }
        }
        let mut string: Option<String> = Some(String::new());
        for kind in &kinds {
            match kind {
                TokenKind::StrLit { value, enc } => {
                    if let Some(s) = string.as_mut() {
                        s.push_str(&enc.decode_lossy_utf8(value));
                    }
                }
                _ => string = None,
            }
        }
        if let Some(s) = string {
            return Ok(AttrArgs::StringLit(s));
        }
        // A flat comma-separated list of bare idents, integer literals,
        // and string literals (`nonnull(1, 2)`, `format(printf, 1, 2)`).
        let mut pieces: Vec<Vec<TokenKind>> = vec![Vec::new()];
        let mut depth = 0usize;
        for kind in &kinds {
            match kind {
                TokenKind::Punct(Punct::LParen) => depth += 1,
                TokenKind::Punct(Punct::RParen) => depth -= 1,
                TokenKind::Punct(Punct::Comma) if depth == 0 => {
                    pieces.push(Vec::new());
                    continue;
                }
                _ => {}
            }
            pieces.last_mut().unwrap().push(kind.clone());
        }
        let mut list = Vec::with_capacity(pieces.len());
        for piece in &pieces {
            let arg = if piece.len() == 1 {
                match &piece[0] {
                    TokenKind::Ident { value } => Some(AttrArg::Ident(value.clone())),
                    TokenKind::Kw(kw) => Some(AttrArg::Ident(kw.as_ref().to_owned())),
                    TokenKind::IntConst { value, .. } => {
                        i64::try_from(*value).ok().map(AttrArg::Int)
                    }
                    TokenKind::CharConst { value, .. } => Some(AttrArg::Int(i64::from(*value))),
                    TokenKind::StrLit { value, enc } => {
                        Some(AttrArg::Str(enc.decode_lossy_utf8(value)))
                    }
                    _ => None,
                }
            } else if !piece.is_empty()
                && piece.iter().all(|k| matches!(k, TokenKind::StrLit { .. }))
            {
                let mut s = String::new();
                for k in piece {
                    if let TokenKind::StrLit { value, enc } = k {
                        s.push_str(&enc.decode_lossy_utf8(value));
                    }
                }
                Some(AttrArg::Str(s))
            } else {
                None
            };
            match arg {
                Some(arg) => list.push(arg),
                None => return Ok(AttrArgs::Other),
            }
        }
        Ok(AttrArgs::List(list))
    }

    /// Parse one nesting level deeper.
    fn nested<T>(&mut self, what: &str, parse: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        self.deepen(what, 1)?;
        let result = parse(self);
        self.depth -= 1;
        result
    }

    fn spanned(&self, lo: usize) -> Span {
        self.tokens[lo]
            .span
            .union(&self.tokens[self.cursor - 1].span)
    }

    fn consume_expect(&mut self, kind: TokenKind) -> Result<()> {
        if let Ok(tok) = self.peek()
            && tok.kind == kind
        {
            self.consume(1);
            Ok(())
        } else {
            Err(self.error(&format!("expected {kind}")))
        }
    }
}

impl Parser {
    // ----- external declarations (FE-15) -----------------------------------

    /// An external declaration (6.9): a function definition (`ret f(params) { ... }`)
    /// or a declaration (`specifiers init-declarator-list ;`).
    /// `_Static_assert ( conditional-expression [, string-literal] ) ;`
    /// (6.7.12): the message is kept as its decoded spelling, for sema's diagnostic.
    fn parse_static_assert(&mut self) -> Result<(Expr, Option<String>)> {
        self.consume(1); // `static_assert`
        self.consume_expect(TokenKind::Punct(Punct::LParen))?;
        let expr = self.parse_cond()?;
        let message = if self.eat(TokenKind::Punct(Punct::Comma)) {
            Some(self.parse_string_literal()?)
        } else {
            None
        };
        self.consume_expect(TokenKind::Punct(Punct::RParen))?;
        self.consume_expect(TokenKind::Punct(Punct::SemiColon))?;
        Ok((expr, message))
    }

    /// One or more adjacent string literals, concatenated (6.4.5p3) into the
    /// decoded message text.
    fn parse_string_literal(&mut self) -> Result<String> {
        let mut out = String::new();
        let mut seen = false;
        while let TokenKind::StrLit { value: part, enc } = &self.peek()?.kind {
            out.push_str(&enc.decode_lossy_utf8(part));
            seen = true;
            self.consume(1);
        }
        if !seen {
            return Err(self.error("expected a string literal"));
        }
        Ok(out)
    }

    /// One or more adjacent plain string literals for an `asm` template or
    /// operand string (GCC rejects wide/UTF-prefixed literals here).
    fn parse_asm_string(&mut self) -> Result<String> {
        let mut out = String::new();
        let mut seen = false;
        while let TokenKind::StrLit { value: part, enc } = &self.peek()?.kind {
            if *enc != StrEnc::Plain {
                return Err(self.error("wide string literal is not allowed in `asm`"));
            }
            out.push_str(&String::from_utf8_lossy(part));
            seen = true;
            self.consume(1);
        }
        if !seen {
            return Err(self.error("expected a string literal in `asm`"));
        }
        Ok(out)
    }

    fn parse_file_asm(&mut self) -> Result<ExtDecl> {
        let lo = self.cursor;
        self.consume(1); // `asm`
        if matches!(
            self.peek().map(|t| &t.kind),
            Ok(TokenKind::Kw(Kw::volatile | Kw::inline | Kw::goto))
        ) {
            return Err(self.error("qualifiers are not allowed on file-scope `asm`"));
        }
        self.consume_expect(TokenKind::Punct(Punct::LParen))?;
        let template = self.parse_asm_string()?;
        if matches!(
            self.peek().map(|t| &t.kind),
            Ok(TokenKind::Punct(Punct::Colon | Punct::ColonColon))
        ) {
            return Err(self.error("extended `asm` is not allowed at file scope"));
        }
        self.consume_expect(TokenKind::Punct(Punct::RParen))?;
        self.consume_expect(TokenKind::Punct(Punct::SemiColon))?;
        Ok(ExtDecl {
            kind: ExtDeclKind::FileAsm { template },
            span: self.spanned(lo),
        })
    }

    /// Split `Punct::ColonColon` into two logical colons for GNU extended `asm`.
    fn eat_asm_colon(&mut self, pending_colon: &mut bool) -> bool {
        if *pending_colon {
            *pending_colon = false;
            return true;
        }
        if self.eat(TokenKind::Punct(Punct::Colon)) {
            return true;
        }
        if self.eat(TokenKind::Punct(Punct::ColonColon)) {
            *pending_colon = true;
            return true;
        }
        false
    }

    fn at_asm_clause_end(&self, pending_colon: bool) -> bool {
        pending_colon
            || matches!(
                self.peek().map(|t| &t.kind),
                Ok(TokenKind::Punct(
                    Punct::Colon | Punct::ColonColon | Punct::RParen
                ))
            )
    }

    fn parse_asm_operands(&mut self, pending_colon: bool) -> Result<Vec<AsmOperand>> {
        let mut ops = Vec::new();
        if self.at_asm_clause_end(pending_colon) {
            return Ok(ops);
        }
        loop {
            let op_lo = self.cursor;
            let name = if self.eat(TokenKind::Punct(Punct::LBracket)) {
                let id = match self.peek()?.kind.clone() {
                    TokenKind::Ident { value: id } => {
                        self.consume(1);
                        id
                    }
                    _ => return Err(self.error("expected symbolic operand name in `asm`")),
                };
                self.consume_expect(TokenKind::Punct(Punct::RBracket))?;
                Some(id)
            } else {
                None
            };
            let constraint = self.parse_asm_string()?;
            self.consume_expect(TokenKind::Punct(Punct::LParen))?;
            let expr = self.parse_expr()?;
            self.consume_expect(TokenKind::Punct(Punct::RParen))?;
            ops.push(AsmOperand { name, constraint, expr, span: self.spanned(op_lo) });
            if !self.eat(TokenKind::Punct(Punct::Comma)) {
                break;
            }
        }
        Ok(ops)
    }

    fn parse_asm_clobbers(&mut self, pending_colon: bool) -> Result<Vec<(String, Span)>> {
        let mut clobbers = Vec::new();
        if self.at_asm_clause_end(pending_colon) {
            return Ok(clobbers);
        }
        loop {
            let cl_lo = self.cursor;
            let reg = self.parse_asm_string()?;
            clobbers.push((reg, self.spanned(cl_lo)));
            if !self.eat(TokenKind::Punct(Punct::Comma)) {
                break;
            }
        }
        Ok(clobbers)
    }

    fn parse_asm_goto_labels(&mut self, pending_colon: bool) -> Result<Vec<(String, u32, Span)>> {
        let mut labels = Vec::new();
        if self.at_asm_clause_end(pending_colon) {
            return Ok(labels);
        }
        loop {
            let lbl_lo = self.cursor;
            let name = self.parse_ident()?;
            let occ = self.next_label;
            self.next_label += 1;
            labels.push((name, occ, self.spanned(lbl_lo)));
            if !self.eat(TokenKind::Punct(Punct::Comma)) {
                break;
            }
        }
        Ok(labels)
    }

    fn parse_asm_stmt(&mut self) -> Result<Stmt> {
        let lo = self.cursor;
        self.consume(1); // `asm`
        let mut volatile = false;
        let mut inline = false;
        let mut goto = false;
        loop {
            match self.peek().map(|t| &t.kind) {
                Ok(TokenKind::Kw(Kw::volatile)) => {
                    if volatile {
                        return Err(self.error("duplicate `volatile` qualifier on `asm`"));
                    }
                    volatile = true;
                    self.consume(1);
                }
                Ok(TokenKind::Kw(Kw::inline)) => {
                    if inline {
                        return Err(self.error("duplicate `inline` qualifier on `asm`"));
                    }
                    inline = true;
                    self.consume(1);
                }
                Ok(TokenKind::Kw(Kw::goto)) => {
                    if goto {
                        return Err(self.error("duplicate `goto` qualifier on `asm`"));
                    }
                    goto = true;
                    self.consume(1);
                }
                _ => break,
            }
        }
        self.consume_expect(TokenKind::Punct(Punct::LParen))?;
        let template = self.parse_asm_string()?;
        let mut pending_colon = false;
        let mut extended = false;
        let mut outputs = Vec::new();
        let mut inputs = Vec::new();
        let mut clobbers = Vec::new();
        let mut goto_labels = Vec::new();
        if self.eat_asm_colon(&mut pending_colon) {
            extended = true;
            outputs = self.parse_asm_operands(pending_colon)?;
            if self.eat_asm_colon(&mut pending_colon) {
                inputs = self.parse_asm_operands(pending_colon)?;
                if self.eat_asm_colon(&mut pending_colon) {
                    clobbers = self.parse_asm_clobbers(pending_colon)?;
                    if self.eat_asm_colon(&mut pending_colon) {
                        if !goto {
                            return Err(self.error("unexpected `:` in non-goto `asm` statement"));
                        }
                        goto_labels = self.parse_asm_goto_labels(pending_colon)?;
                        if pending_colon
                            || matches!(
                                self.peek().map(|t| &t.kind),
                                Ok(TokenKind::Punct(Punct::Colon | Punct::ColonColon))
                            )
                        {
                            return Err(self.error("unexpected `:` after `asm goto` label list"));
                        }
                    }
                }
            }
        }
        if goto {
            if goto_labels.is_empty() {
                return Err(self.error("`asm goto` requires at least one target label"));
            }
            extended = true;
        }
        self.consume_expect(TokenKind::Punct(Punct::RParen))?;
        self.consume_expect(TokenKind::Punct(Punct::SemiColon))?;
        Ok(Stmt {
            kind: StmtKind::Asm(AsmStmt {
                template,
                extended,
                volatile,
                inline,
                goto,
                outputs,
                inputs,
                clobbers,
                goto_labels,
            }),
            attrs: Vec::new(),
            span: self.spanned(lo),
        })
    }

    fn parse_ext_decl(&mut self) -> Result<ExtDecl> {
        let lo = self.cursor;
        // A bare `;` is an empty declaration (gcc accepts it with at
        // most a pedantic note; sqlite's extension-init macro expands
        // to one at file scope when it is a no-op).
        if self.eat(TokenKind::Punct(Punct::SemiColon)) {
            return Ok(ExtDecl {
                kind: ExtDeclKind::AttrDecl(Vec::new()),
                span: self.spanned(lo),
            });
        }
        if self.at(TokenKind::Kw(Kw::asm)) {
            return self.parse_file_asm();
        }
        if self.at(TokenKind::Kw(Kw::extension))
            && matches!(self.peek2().map(|t| &t.kind), Some(TokenKind::Kw(Kw::asm)))
        {
            self.consume(1);
            return self.parse_file_asm();
        }
        if self.at(TokenKind::Kw(Kw::static_assert)) {
            let (expr, message) = self.parse_static_assert()?;
            return Ok(ExtDecl {
                kind: ExtDeclKind::StaticAssert { expr, message },
                span: self.spanned(lo),
            });
        }
        if self.at_attr_start() {
            // An attribute declaration (`[[...]] ;`) or a declaration whose
            // specifiers carry the attributes: peek past them to tell.
            let save = self.cursor;
            let attrs = self.parse_attrs()?;
            if self.eat(TokenKind::Punct(Punct::SemiColon)) {
                return Ok(ExtDecl { kind: ExtDeclKind::AttrDecl(attrs), span: self.spanned(lo) });
            }
            self.cursor = save;
        }
        self.parse_decl_or_def(lo, DeclContext::File)
    }

    fn parse_decl_or_def(&mut self, lo: usize, context: DeclContext) -> Result<ExtDecl> {
        let (
            storage,
            func_specs,
            base,
            spec_attrs,
            aligns,
            item_lo,
            name,
            mut derived,
            trailing_attrs,
        ) = match self.parse_decl_head()? {
            DeclHead::Tag(spec, attrs) => {
                let kind = ExtDeclKind::TagDecl(spec, attrs);
                return Ok(ExtDecl { kind, span: self.spanned(lo) });
            }
            DeclHead::EnumTag(spec, attrs) => {
                let kind = ExtDeclKind::EnumDecl(spec, attrs);
                return Ok(ExtDecl { kind, span: self.spanned(lo) });
            }
            DeclHead::Item(item) => item,
        };

        // `{` opens a function definition when the sole declarator derives a
        // function first (6.9.2). An old-style definition instead runs a
        // parameter declaration list between `)` and `{` (6.9.1p2); a type
        // specifier there can only begin that list, so it decides the form
        // (a following `;` falls through to a declaration, which sema
        // rejects for carrying an identifier list).
        let kr_head =
            matches!(derived.first(), Some(Derived::Func { kr_names, .. }) if !kr_names.is_empty());
        let kr_definition = kr_head
            && (self.at(TokenKind::Punct(Punct::LBrace))
                || self.peek().is_ok_and(|t| self.is_type_start(&t.kind)));
        if context != DeclContext::ForInit
            && (self.at(TokenKind::Punct(Punct::LBrace)) || kr_definition)
        {
            if !matches!(derived.first(), Some(Derived::Func { .. })) {
                return Err(self.error("expected ';'"));
            }
            if matches!(base, ParsedBase::Auto(_) | ParsedBase::GnuAuto { .. }) {
                return Err(self.error("`auto` type inference is not allowed on a function"));
            }
            if let Some(first) = aligns.first() {
                return Err(first
                    .span
                    .clone()
                    .into_error(anyhow!("alignment specifier is not allowed on a function")));
            }
            let Derived::Func {
                params,
                varargs,
                empty_parens,
                kr_names,
                attrs: func_derived_attrs,
                ..
            } = derived.remove(0)
            else {
                unreachable!("just matched");
            };
            // gcc: a GNU attribute after the declarator in a definition is
            // an error (a C23 one is only warned about and ignored).
            if func_derived_attrs
                .iter()
                .chain(&trailing_attrs)
                .any(|a| a.style == AttrStyle::Gnu)
            {
                return Err(self.error(
                    "attributes should be specified before the declarator in a function definition",
                ));
            }
            let mut func_attrs = func_derived_attrs;
            func_attrs.extend(trailing_attrs);
            // The function's own name is an ordinary identifier from here on
            // (shadowing any outer typedef of the same name), and its
            // parameters are ordinary identifiers in a scope enclosing the
            // body's outermost block (6.2.1p4: they share that scope, which
            // the compound statement then nests inside for parsing). An
            // old-style definition's declaration list sits in that scope too.
            self.bind_name(&name, storage.class == Some(StorageClass::Typedef));
            self.push_scope();
            let mut kr_decls = Vec::new();
            if kr_names.is_empty() {
                for param in &params {
                    if let Some(param_name) = &param.name {
                        self.bind_name(param_name, false);
                    }
                }
            } else {
                for (kr_name, _) in &kr_names {
                    self.bind_name(kr_name, false);
                }
                while !self.at(TokenKind::Punct(Punct::LBrace)) {
                    let (
                        pstorage,
                        pfunc_specs,
                        pbase,
                        pspec_attrs,
                        paligns,
                        pitem_lo,
                        pname,
                        pderived,
                        pattrs,
                    ) = match self.parse_decl_head()? {
                        DeclHead::Item(item) => item,
                        DeclHead::Tag(..) | DeclHead::EnumTag(..) => {
                            return Err(self.error("expected '{'"));
                        }
                    };
                    if let Some(first) = paligns.first() {
                        return Err(first.span.clone().into_error(anyhow!(
                            "alignment specifier is not allowed on a parameter"
                        )));
                    }
                    let items = self.parse_init_declarator_list(
                        pstorage,
                        pfunc_specs,
                        pbase,
                        pspec_attrs,
                        pitem_lo,
                        pname,
                        pderived,
                        pattrs,
                    )?;
                    for item in items {
                        if item.init.is_some() {
                            return Err(self.error(
                                "an old-style parameter declaration cannot have an initializer",
                            ));
                        }
                        kr_decls.push(Param {
                            ty: item.ty,
                            name: Some(item.name),
                            storage: item.storage,
                            attrs: item.attrs,
                            func_specs: item.func_specs,
                            span: item.span,
                        });
                    }
                }
            }
            let header = FuncHeader {
                ret: ParsedType { base, derived, attrs: Vec::new() },
                name,
                params,
                varargs,
                empty_parens,
                kr_names,
                kr_decls,
                storage,
                attrs: spec_attrs,
                func_attrs,
                func_specs,
                asm_label: self.pending_asm.take(),
                pragma_visibility: self.visibility_at(lo),
            };
            let body = if context == DeclContext::Block {
                self.nested("function definition", Self::parse_comp_stmt)?
            } else {
                self.parse_comp_stmt()?
            };
            self.pop_scope();
            return Ok(ExtDecl {
                kind: ExtDeclKind::FuncDef { header, body, fenv_access: self.file_fenv_access },
                span: self.spanned(lo),
            });
        }

        let decls = self.parse_init_declarator_list(
            storage,
            func_specs,
            base,
            spec_attrs,
            item_lo,
            name,
            derived,
            trailing_attrs,
        )?;
        Ok(ExtDecl { kind: ExtDeclKind::Decl(decls, aligns), span: self.spanned(lo) })
    }

    /// Parse `declaration-specifiers` and the first declarator (6.7.1), shared
    /// by external declarations, function definitions, and block declarations.
    fn parse_decl_head(&mut self) -> Result<DeclHead> {
        let (storage, func_specs, base_ty, quals, spec_attrs, aligns) =
            self.parse_type_specifiers(true, true)?;
        let base = qualified_base(quals, base_ty);
        if self.at(TokenKind::Punct(Punct::SemiColon)) {
            // `struct S;`, `struct S { ... };`: the declaration is the tag's
            // (N3220 6.7.3.4p7), and a storage class on it is useless but
            // harmless; nothing else may declare no declarator
            if let ParsedBase::Record { spec, .. } = base {
                self.consume(1);
                return Ok(DeclHead::Tag(spec, spec_attrs));
            }
            if let ParsedBase::Enum { spec, .. } = base {
                self.consume(1);
                return Ok(DeclHead::EnumTag(spec, spec_attrs));
            }
            return Err(self.error("declaration must declare an identifier"));
        }
        let item_lo = self.cursor;
        let (name, derived, trailing_attrs) = self.parse_declarator(Naming::Required)?;
        let name = name.ok_or_else(|| self.error("expected an identifier"))?;
        Ok(DeclHead::Item((
            storage,
            func_specs,
            base,
            spec_attrs,
            aligns,
            item_lo,
            name,
            derived,
            trailing_attrs,
        )))
    }

    /// Parse an optional initializer for the first declarator, any remaining
    /// comma-separated init-declarators, and the terminating `;` (6.7.1).
    fn parse_init_declarator_list(
        &mut self,
        storage: StorageSpecs,
        func_specs: FuncSpecs,
        base: ParsedBase,
        spec_attrs: Vec<Attr>,
        mut item_lo: usize,
        mut name: String,
        mut derived: Vec<Derived>,
        mut trailing_attrs: Vec<Attr>,
    ) -> Result<Vec<InitDeclarator>> {
        let mut declarators = Vec::new();
        let gnu_auto = matches!(base, ParsedBase::GnuAuto { .. });
        loop {
            // The declarator is complete, so its name enters scope now —
            // before the initializer (6.2.1p7): `T T = 5;` names a variable
            // `T` whose initializer reads that variable, and a typedef name
            // is visible to the declarators that follow it in this list.
            // Sizes inside the declarator itself were parsed before this
            // point and still saw any outer binding.
            if !gnu_auto {
                self.bind_name(&name, storage.class == Some(StorageClass::Typedef));
            } else if !derived.is_empty() {
                return Err(self.error_at(
                    item_lo,
                    "`__auto_type` declarator must be a plain identifier",
                ));
            } else if storage.class == Some(StorageClass::Typedef) {
                return Err(self.error_at(item_lo, "`__auto_type` cannot declare a typedef"));
            }
            let item_attrs = std::mem::take(&mut trailing_attrs);
            // the asm label the declarator parse left behind, if any
            let asm_label = self.pending_asm.take();
            let init = if self.eat(TokenKind::Punct(Punct::Eq)) {
                Some(self.parse_initializer()?)
            } else if gnu_auto {
                return Err(
                    self.error_at(item_lo, "`__auto_type` declaration requires an initializer")
                );
            } else {
                None
            };
            if gnu_auto {
                self.bind_name(&name, false);
            }
            declarators.push(InitDeclarator {
                name,
                ty: ParsedType { base: base.clone(), derived, attrs: spec_attrs.clone() },
                init,
                span: self.spanned(item_lo),
                storage,
                attrs: item_attrs,
                func_specs,
                asm_label,
                pragma_visibility: self.visibility_at(item_lo),
            });
            if !self.eat(TokenKind::Punct(Punct::Comma)) {
                break;
            }
            if gnu_auto {
                return Err(self.error("`__auto_type` declaration must have a single declarator"));
            }
            item_lo = self.cursor;
            let (next_name, next_derived, next_trailing) =
                self.parse_declarator(Naming::Required)?;
            name = next_name.ok_or_else(|| self.error("expected an identifier"))?;
            derived = next_derived;
            trailing_attrs = next_trailing;
        }
        self.consume_expect(TokenKind::Punct(Punct::SemiColon))?;
        Ok(declarators)
    }

    /// `initializer` (6.7.10): an assignment expression or a braced list of
    /// optionally designated initializers, with an optional trailing comma.
    /// The list may be empty (C23 `= {}`); sema checks it against the type.
    fn parse_initializer(&mut self) -> Result<Initializer> {
        if !self.at(TokenKind::Punct(Punct::LBrace)) {
            return Ok(Initializer::Expr(self.parse_assign()?));
        }
        let lo = self.cursor;
        self.consume(1);
        let mut items = Vec::new();
        while !self.eat(TokenKind::Punct(Punct::RBrace)) {
            let designators = self.parse_designation()?;
            let init = self.nested("initializer", Self::parse_initializer)?;
            items.push(InitItem { designators, init });
            if !self.eat(TokenKind::Punct(Punct::Comma)) {
                self.consume_expect(TokenKind::Punct(Punct::RBrace))?;
                break;
            }
        }
        Ok(Initializer::List { items, span: self.spanned(lo) })
    }

    /// An optional `designation` (6.7.10): designators followed by `=`.
    fn parse_designation(&mut self) -> Result<Vec<Designator>> {
        // GNU's obsolete form takes a bare member name and `:` in
        // place of `.name =` (`{a: 1}`); gcc accepts only that single
        // -member shape (no subscripts or chains) with a pedantic
        // warning. An identifier-colon here cannot be a positional
        // initializer (a conditional would need its `?` first).
        if matches!(self.peek().map(|t| &t.kind), Ok(TokenKind::Ident { .. }))
            && matches!(
                self.peek2().map(|t| &t.kind),
                Some(TokenKind::Punct(Punct::Colon))
            )
        {
            let lo = self.cursor;
            let name = self.parse_ident()?;
            self.consume(1);
            self.warnings.push(Warning {
                span: self.spanned(lo),
                message: "obsolete use of designated initializer with `:`".into(),
                pedantic: true,
                always: false,
            });
            return Ok(vec![Designator::Member { name, span: self.spanned(lo) }]);
        }
        let mut designators = Vec::new();
        loop {
            if self.eat(TokenKind::Punct(Punct::LBracket)) {
                let index = self.parse_cond()?;
                if self.eat(TokenKind::Punct(Punct::Ellipsis)) {
                    let hi = self.parse_cond()?;
                    self.consume_expect(TokenKind::Punct(Punct::RBracket))?;
                    designators.push(Designator::Range(index, hi));
                    continue;
                }
                self.consume_expect(TokenKind::Punct(Punct::RBracket))?;
                designators.push(Designator::Index(index));
            } else if self.at(TokenKind::Punct(Punct::Dot)) {
                let lo = self.cursor;
                self.consume(1);
                let name = self.parse_ident()?;
                designators.push(Designator::Member { name, span: self.spanned(lo) });
            } else {
                break;
            }
        }
        if !designators.is_empty() {
            self.consume_expect(TokenKind::Punct(Punct::Eq))?;
        }
        Ok(designators)
    }

    /// Fold a specifier run (`unsigned long int`, `long long`, ...) into one
    /// canonical `CType` (FE-13). Order is free (6.7.2p2: `int long unsigned`
    /// is legal), so the run is gathered into counts first and validated as a
    /// combination.
    #[allow(clippy::type_complexity)]
    fn parse_type_specifiers(
        &mut self,
        allow_storage: bool,
        allow_alignas: bool,
    ) -> Result<(
        StorageSpecs,
        FuncSpecs,
        ParsedBase,
        Quals,
        Vec<Attr>,
        Vec<AlignSpec>,
    )> {
        // the base-type keyword, at most one of: void bool char int float
        // double _BitInt
        let mut base: Option<Kw> = None;
        // `_BitInt`'s width expression and the specifier's span
        let mut bitint: Option<(Expr, Span)> = None;
        // an IEC 60559 `_FloatN` type name: recognised contextually (only
        // when it does not currently name a typedef, as glibc's headers
        // typedef these names for older compilers)
        let mut floatn: Option<CType> = None;
        // a struct/union specifier, which excludes every other type specifier
        let mut record: Option<Rc<RecordSpec>> = None;
        // an enumeration specifier (6.7.2.2), likewise exclusive
        let mut enumeration: Option<Rc<EnumSpec>> = None;
        // attribute specifiers anywhere in the run (6.7.13)
        let mut attrs: Vec<Attr> = Vec::new();
        // alignment specifiers (`alignas`/`_Alignas`, 6.7.5)
        let mut aligns: Vec<AlignSpec> = Vec::new();
        // type qualifiers (6.7.4), in any position and any number of times
        let mut quals = Quals::NONE;
        let mut signed: Option<bool> = None;
        let mut longs = 0u8;
        let mut short = false;
        // `_Complex` (6.7.2p2), which only combines with a floating base
        let mut complex = false;
        // the storage-class specifiers (6.7.2): at most one primary class,
        // plus optional `_Thread_local` (which may combine with `static` or
        // `extern`, 6.7.1p2); type names (casts, `sizeof`) carry none
        // (6.7.7.4). C23 `auto` may pair with another storage class when
        // inferring the type.
        let mut storage: Option<StorageClass> = None;
        let mut has_auto = false;
        let mut gnu_auto = false;
        let mut thread_local = false;
        let mut constexpr_spec = false;
        // a typedef name (6.7.2p2), at most one, and never together with any
        // other type specifier — qualifiers, a storage class, and function
        // specifiers may join it
        let mut typedef_name: Option<String> = None;
        let mut atomic_spec: Option<Rc<AtomicSpec>> = None;
        let mut typeof_spec = None;
        let mut atomic_qual = false;
        // the function specifiers (6.7.4), in any position and any number of
        // times; sema decides where each is allowed
        let mut func_specs = FuncSpecs::default();
        // the `_Complex` keyword, for a plain one's warning
        let mut complex_span: Option<Span> = None;
        // GNU `__extension__` in a declaration changes nothing but the
        // pedantic warnings, which it silences as in gcc
        let mut extension = self.extension > 0;

        self.reject_tbd_syntax()?;
        loop {
            if self.at(TokenKind::Kw(Kw::extension)) {
                self.consume(1);
                extension = true;
                continue;
            }
            if self.at_attr_start() {
                attrs.extend(self.parse_attrs()?);
                continue;
            }
            let Ok(tok) = self.peek() else { break };
            let TokenKind::Kw(kw) = &tok.kind else {
                // the lexer hack: an identifier that currently names a type
                // is a type specifier; any other identifier ends the run and
                // is the declarator's name
                let TokenKind::Ident { value } = &tok.kind else {
                    break;
                };
                if floatn.is_none()
                    && typedef_name.is_none()
                    && record.is_none()
                    && enumeration.is_none()
                    && atomic_spec.is_none()
                    && typeof_spec.is_none()
                    && !gnu_auto
                    && base.is_none()
                    && signed.is_none()
                    && !short
                    && longs == 0
                    && !has_auto
                    && let Some(fty) = floatn_base(value)
                {
                    floatn = Some(fty);
                    self.consume(1);
                    continue;
                }
                // Only while no type specifier has been seen yet is an
                // identifier a specifier at all: once a base keyword or a
                // typedef name is in the run, the next identifier is the
                // declarator's name — `int T;` and `T T;` declare a variable
                // `T`, they do not repeat the type.
                if typedef_name.is_some()
                    || record.is_some()
                    || enumeration.is_some()
                    || atomic_spec.is_some()
                    || typeof_spec.is_some()
                    || gnu_auto
                    || base.is_some()
                    || floatn.is_some()
                    || signed.is_some()
                    || short
                    || longs > 0
                    || complex
                    || !self.is_typedef_name(value)
                {
                    break;
                }
                typedef_name = Some(value.clone());
                self.consume(1);
                continue;
            };
            match kw {
                Kw::void | Kw::bool | Kw::char | Kw::int | Kw::int128 | Kw::float | Kw::double => {
                    if base.is_some() {
                        return Err(self.error("two base types in one specifier run"));
                    }
                    base = Some(kw.clone());
                }
                // `_BitInt ( constant-expression )`, which `signed` or
                // `unsigned` may join
                Kw::_BitInt => {
                    if base.is_some() {
                        return Err(self.error("two base types in one specifier run"));
                    }
                    let lo = self.cursor;
                    self.consume(1);
                    self.consume_expect(TokenKind::Punct(Punct::LParen))?;
                    let width = self.nested("expression", Self::parse_cond)?;
                    self.consume_expect(TokenKind::Punct(Punct::RParen))?;
                    base = Some(Kw::_BitInt);
                    bitint = Some((width, self.spanned(lo)));
                    continue;
                }
                Kw::signed | Kw::unsigned => {
                    if signed.is_some() {
                        return Err(self.error("both `signed` and `unsigned` in one specifier run"));
                    }
                    signed = Some(*kw == Kw::signed);
                }
                Kw::long => {
                    if longs == 2 {
                        return Err(self.error("`long long long` is too long"));
                    }
                    longs += 1;
                }
                Kw::short => {
                    if short {
                        return Err(self.error("duplicate `short`"));
                    }
                    short = true;
                }
                Kw::_Complex => {
                    if complex {
                        return Err(self.error("duplicate `_Complex`"));
                    }
                    complex = true;
                    complex_span = Some(tok.span.clone());
                }
                Kw::_const => quals |= Quals::CONST,
                Kw::volatile => quals |= Quals::VOLATILE,
                Kw::restrict => quals |= Quals::RESTRICT,
                Kw::_typeof | Kw::typeof_unqual => {
                    if typeof_spec.is_some() {
                        return Err(self.error("two base types in one specifier run"));
                    }
                    let unqual = *kw == Kw::typeof_unqual;
                    let lo = self.cursor;
                    self.consume(1);
                    let is_type = self.type_name_ahead();
                    self.consume_expect(TokenKind::Punct(Punct::LParen))?;
                    let operand = if is_type {
                        TypeofOperand::Type(self.nested("type name", Self::parse_type_name)?)
                    } else {
                        TypeofOperand::Expr(self.nested("expression", Self::parse_expr)?)
                    };
                    self.consume_expect(TokenKind::Punct(Punct::RParen))?;
                    typeof_spec = Some(Rc::new(TypeofSpec {
                        operand,
                        unqual,
                        span: self.spanned(lo),
                    }));
                    continue;
                }
                Kw::_Atomic => {
                    if self
                        .peek2()
                        .is_some_and(|t| t.kind == TokenKind::Punct(Punct::LParen))
                    {
                        if atomic_spec.is_some() {
                            return Err(self.error("two base types in one specifier run"));
                        }
                        let lo = self.cursor;
                        self.consume(2); // `_Atomic` `(`
                        let inner = self.nested("type name", Self::parse_type_name)?;
                        self.consume_expect(TokenKind::Punct(Punct::RParen))?;
                        let id = self.next_atomic;
                        self.next_atomic += 1;
                        atomic_spec = Some(Rc::new(AtomicSpec {
                            id,
                            ty: RefCell::new(Some(inner)),
                            span: self.spanned(lo),
                        }));
                        continue;
                    }
                    atomic_qual = true;
                }
                Kw::auto => {
                    if !allow_storage {
                        return Err(self.error("storage class specifier in a type name"));
                    }
                    if has_auto {
                        return Err(self.error("multiple storage classes in one declaration"));
                    }
                    has_auto = true;
                }
                Kw::gnu_auto => {
                    if !allow_storage {
                        return Err(self.error("`__auto_type` is not allowed in a type name"));
                    }
                    if gnu_auto {
                        return Err(self.error("two base types in one specifier run"));
                    }
                    gnu_auto = true;
                }
                Kw::thread_local => {
                    if !allow_storage {
                        return Err(self.error("storage class specifier in a type name"));
                    }
                    if thread_local {
                        return Err(self.error("duplicate `_Thread_local`"));
                    }
                    thread_local = true;
                }
                Kw::constexpr => {
                    if !allow_storage {
                        return Err(self.error("storage class specifier in a type name"));
                    }
                    if constexpr_spec {
                        return Err(self.error("duplicate `constexpr`"));
                    }
                    constexpr_spec = true;
                }
                Kw::register | Kw::_static | Kw::_extern | Kw::typedef => {
                    let class = match kw {
                        Kw::register => StorageClass::Register,
                        Kw::_static => StorageClass::Static,
                        Kw::_extern => StorageClass::Extern,
                        _ => StorageClass::Typedef,
                    };
                    if !allow_storage {
                        return Err(self.error("storage class specifier in a type name"));
                    }
                    if storage.is_some() {
                        return Err(self.error("multiple storage classes in one declaration"));
                    }
                    storage = Some(class);
                }
                Kw::inline | Kw::_Noreturn => {
                    if !allow_storage {
                        return Err(self.error("function specifier in a type name"));
                    }
                    if *kw == Kw::inline {
                        func_specs.inline = true;
                    } else {
                        func_specs.noreturn = true;
                    }
                }
                Kw::alignas => {
                    if !allow_alignas {
                        return Err(self.error("alignment specifier is not allowed in a type name"));
                    }
                    let align_lo = self.cursor;
                    self.consume(1);
                    self.consume_expect(TokenKind::Punct(Punct::LParen))?;
                    let is_type = match self.peek().map(|t| &t.kind) {
                        Ok(TokenKind::Kw(Kw::attribute)) => true,
                        Ok(kind) => self.is_type_start(kind),
                        Err(_) => false,
                    };
                    let kind = if is_type {
                        AlignSpecKind::Type(self.parse_type_name()?)
                    } else {
                        AlignSpecKind::Expr(self.nested("expression", Self::parse_cond)?)
                    };
                    self.consume_expect(TokenKind::Punct(Punct::RParen))?;
                    aligns.push(AlignSpec { kind, span: self.spanned(align_lo) });
                    continue;
                }
                Kw::_struct | Kw::union => {
                    if record.is_some() {
                        return Err(self.error("two base types in one specifier run"));
                    }
                    record = Some(self.parse_record_spec()?);
                    continue;
                }
                Kw::_enum => {
                    if enumeration.is_some() {
                        return Err(self.error("two base types in one specifier run"));
                    }
                    enumeration = Some(self.parse_enum_spec()?);
                    continue;
                }
                kw if is_type_kw(kw) => {
                    return Err(self.error("this type specifier is not yet supported (TBD)"));
                }
                _ => break,
            }
            self.consume(1);
        }
        self.reject_tbd_syntax()?;
        let check_tl = |class: Option<StorageClass>| -> Result<StorageSpecs> {
            if thread_local
                && (constexpr_spec
                    || !matches!(
                        class,
                        None | Some(StorageClass::Static | StorageClass::Extern)
                    ))
            {
                return Err(self.error("multiple storage classes in one declaration"));
            }
            if constexpr_spec
                && !matches!(
                    class,
                    None | Some(StorageClass::Static | StorageClass::Register | StorageClass::Auto)
                )
            {
                return Err(self.error("multiple storage classes in one declaration"));
            }
            Ok(StorageSpecs { class, thread_local, constexpr: constexpr_spec })
        };
        let wrap_atomic = |b: ParsedBase| {
            if atomic_qual {
                ParsedBase::AtomicQual { quals: Quals::NONE, base: Box::new(b) }
            } else {
                b
            }
        };
        let exclusive = typeof_spec.map(|spec| ParsedBase::Typeof { quals: Quals::NONE, spec });
        let exclusive = match (exclusive, atomic_spec) {
            (Some(_), Some(_)) => return Err(self.error("two base types in one specifier run")),
            (Some(base), None) => Some(base),
            (None, spec) => spec.map(|spec| ParsedBase::AtomicSpec { quals: Quals::NONE, spec }),
        };
        let exclusive = if gnu_auto {
            if exclusive.is_some() {
                return Err(self.error("two base types in one specifier run"));
            }
            Some(ParsedBase::GnuAuto { quals, atomic: atomic_qual })
        } else {
            exclusive
        };
        if let Some(exclusive) = exclusive {
            if enumeration.is_some()
                || record.is_some()
                || typedef_name.is_some()
                || base.is_some()
                || signed.is_some()
                || short
                || longs > 0
                || complex
            {
                return Err(self.error("two base types in one specifier run"));
            }
            if has_auto {
                if storage.is_some() || thread_local {
                    return Err(self.error("multiple storage classes in one declaration"));
                }
                storage = Some(StorageClass::Auto);
            }
            let base = if gnu_auto {
                exclusive
            } else {
                wrap_atomic(exclusive)
            };
            return Ok((check_tl(storage)?, func_specs, base, quals, attrs, aligns));
        }
        if let Some(spec) = enumeration {
            if record.is_some()
                || typedef_name.is_some()
                || base.is_some()
                || signed.is_some()
                || short
                || longs > 0
                || complex
            {
                return Err(self.error("two base types in one specifier run"));
            }
            if has_auto {
                if storage.is_some() || thread_local {
                    return Err(self.error("multiple storage classes in one declaration"));
                }
                storage = Some(StorageClass::Auto);
            }
            let base = wrap_atomic(ParsedBase::Enum { quals: Quals::NONE, spec });
            return Ok((check_tl(storage)?, func_specs, base, quals, attrs, aligns));
        }
        if let Some(spec) = record {
            if typedef_name.is_some()
                || base.is_some()
                || signed.is_some()
                || short
                || longs > 0
                || complex
            {
                return Err(self.error("two base types in one specifier run"));
            }
            if has_auto {
                if storage.is_some() || thread_local {
                    return Err(self.error("multiple storage classes in one declaration"));
                }
                storage = Some(StorageClass::Auto);
            }
            let base = wrap_atomic(ParsedBase::Record { quals: Quals::NONE, spec });
            return Ok((check_tl(storage)?, func_specs, base, quals, attrs, aligns));
        }

        // A typedef name *is* the type: a keyword specifier after it
        // (`T int`, `T unsigned`) puts two type specifiers in one run.
        if typedef_name.is_some() {
            if base.is_some() || signed.is_some() || short || longs > 0 || complex {
                return Err(self.error("a typedef name cannot combine with other type specifiers"));
            }
            if has_auto {
                return Err(self.error("`auto` cannot combine with a typedef name"));
            }
            let td_quals = if atomic_qual { Quals::NONE } else { quals };
            let base = wrap_atomic(ParsedBase::Typedef(typedef_name.unwrap(), td_quals));
            return Ok((check_tl(storage)?, func_specs, base, quals, attrs, aligns));
        }

        // Validate the combination and canonicalize. `signed` is the default
        // wherever the axis applies; `short`/`long` modify only `int` (alone or
        // spelled out); plain `char` is a third type beside `signed char` and
        // `unsigned char` (6.2.5p15).
        let int = |s, u| CType::Int(if signed.unwrap_or(true) { s } else { u });
        let modified = short || longs > 0 || signed.is_some();
        // a plain `_Complex` is `double _Complex`, as gcc and clang read it,
        // with gcc's pedantic warning (below)
        let plain_complex = complex && base.is_none() && floatn.is_none() && !modified;
        if plain_complex {
            base = Some(Kw::double);
        }
        if base.is_none() && floatn.is_none() && !modified {
            if has_auto {
                if storage == Some(StorageClass::Typedef) {
                    return Err(self.error("multiple storage classes in one declaration"));
                }
                let base = wrap_atomic(ParsedBase::Auto(if atomic_qual {
                    Quals::NONE
                } else {
                    quals
                }));
                return Ok((check_tl(storage)?, func_specs, base, quals, attrs, aligns));
            }
            return Err(self.error("expected a type specifier"));
        }
        if has_auto {
            if storage.is_some() || thread_local {
                return Err(self.error("multiple storage classes in one declaration"));
            }
            storage = Some(StorageClass::Auto);
        }
        let storage = check_tl(storage)?;
        // gated by mode and flags in the driver, as `Sema::warn_pedantic` is
        if plain_complex && !extension {
            self.warnings.push(Warning {
                span: complex_span.take().expect("`_Complex` was seen"),
                message: "ISO C does not support plain `_Complex` meaning `double _Complex`".into(),
                pedantic: true,
                always: false,
            });
        }
        if let Some((width, span)) = bitint
            && floatn.is_none()
        {
            for (other, present) in [("short", short), ("long", longs > 0), ("_Complex", complex)] {
                if present {
                    return Err(self.error(&format!(
                        "both `{other}` and `_BitInt` in one specifier run"
                    )));
                }
            }
            let spec = Rc::new(BitIntSpec { width, signed: signed.unwrap_or(true), span });
            let base = wrap_atomic(ParsedBase::BitInt { quals: Quals::NONE, spec });
            return Ok((storage, func_specs, base, quals, attrs, aligns));
        }
        let ty = if let Some(f) = floatn {
            if base.is_some() || modified || has_auto || gnu_auto {
                return Err(self.error("invalid type specifier combination"));
            }
            f
        } else {
            match base {
                Some(Kw::void) | Some(Kw::bool) | Some(Kw::float) if modified => {
                    return Err(self.error("invalid type specifier combination"));
                }
                Some(Kw::void) => CType::Void,
                Some(Kw::bool) => CType::BOOL,
                Some(Kw::float) => CType::Float,
                Some(Kw::double) if short || signed.is_some() || longs > 1 => {
                    return Err(self.error("invalid type specifier combination"));
                }
                Some(Kw::double) if longs == 1 => CType::LongDouble,
                Some(Kw::double) => CType::Double,
                Some(Kw::char) if short || longs > 0 => {
                    return Err(self.error("invalid type specifier combination"));
                }
                Some(Kw::char) if signed.is_none() => CType::Int(IntTy::Char),
                Some(Kw::char) => int(IntTy::SChar, IntTy::UChar),
                Some(Kw::int128) if short || longs > 0 => {
                    return Err(self.error("invalid type specifier combination"));
                }
                Some(Kw::int128) => int(IntTy::Int128, IntTy::UInt128),
                Some(Kw::int) | None if short && longs > 0 => {
                    return Err(self.error("both `short` and `long` in one specifier run"));
                }
                Some(Kw::int) | None if short => int(IntTy::Short, IntTy::UShort),
                Some(Kw::int) | None if longs == 1 => int(IntTy::Long, IntTy::ULong),
                Some(Kw::int) | None if longs == 2 => int(IntTy::LongLong, IntTy::ULongLong),
                Some(Kw::int) => int(IntTy::Int, IntTy::UInt),
                // a bare `signed`/`unsigned` means `int`
                None if signed.is_some() => int(IntTy::Int, IntTy::UInt),
                None => unreachable!("base.is_none() && !modified handled above"),
                Some(_) => unreachable!("base is only set to a base-type keyword"),
            }
        };
        // the complex types (6.2.5p11) and GNU complex integer types
        let ty = match ty {
            CType::Float
            | CType::Double
            | CType::LongDouble
            | CType::Float32
            | CType::Float64
            | CType::Float32x
            | CType::Float64x
            | CType::Float128
                if complex =>
            {
                CType::Complex(Box::new(ty))
            }
            CType::Int(i) if complex && i != IntTy::Bool => {
                if !extension {
                    self.warnings.push(Warning {
                        span: complex_span.expect("`_Complex` was seen"),
                        message: "ISO C does not support complex integer types".into(),
                        pedantic: true,
                        always: false,
                    });
                }
                CType::Complex(Box::new(ty))
            }
            _ if complex => return Err(self.error("invalid type specifier combination")),
            ty => ty,
        };
        Ok((
            storage,
            func_specs,
            wrap_atomic(ParsedBase::Type(ty)),
            quals,
            attrs,
            aligns,
        ))
    }

    /// `struct-or-union identifier? { member-declaration-list }` or
    /// `struct-or-union identifier` (N3220 6.7.3.2), from the keyword on.
    fn parse_record_spec(&mut self) -> Result<Rc<RecordSpec>> {
        let lo = self.cursor;
        let kind = if self.at(TokenKind::Kw(Kw::_struct)) {
            RecordKind::Struct
        } else {
            RecordKind::Union
        };
        self.consume(1);
        // attributes between the keyword and the tag appertain to the type
        let mut attrs = if self.at_attr_start() {
            self.parse_attrs()?
        } else {
            Vec::new()
        };
        let tag = match self.peek()?.kind {
            TokenKind::Ident { .. } => Some(self.parse_ident()?),
            _ => None,
        };
        let members = if self.at(TokenKind::Punct(Punct::LBrace)) {
            Some(RefCell::new(
                self.nested("declaration", Self::parse_member_decls)?,
            ))
        } else if tag.is_none() {
            return Err(self.error("expected `{` or a tag name"));
        } else {
            None
        };
        // as in gcc, the state at the closing `}` (just consumed) governs
        // the whole body, whatever changed it between the members
        let pack = match self.pack.partition_point(|&(at, _)| at < self.cursor) {
            0 => None,
            n => self.pack[n - 1].1,
        };
        // GNU attributes immediately following `}` of a record definition
        // appertain to the record type itself (e.g. `struct S { ... }
        // __attribute__((aligned(16))) v;`).
        if members.is_some() {
            while self.at(TokenKind::Kw(Kw::attribute)) {
                attrs.extend(self.parse_gnu_attrs()?);
            }
        }
        let id = self.next_record;
        self.next_record += 1;
        Ok(Rc::new(RecordSpec {
            id,
            kind,
            tag,
            members,
            attrs,
            pack,
            span: self.spanned(lo),
        }))
    }

    /// `enum identifier? (: type-specifiers)? ({ enumerator-list })?`
    /// (N3220 6.7.2.2), from the keyword on. The fixed underlying type (a
    /// C23 spelling gcc also accepts earlier) is a plain integer specifier
    /// run of its own. Each enumerator joins the ordinary identifiers of
    /// the enclosing scope for the lexer hack, once its value is parsed.
    fn parse_enum_spec(&mut self) -> Result<Rc<EnumSpec>> {
        let lo = self.cursor;
        self.consume(1); // `enum`
        let attrs = if self.at_attr_start() {
            self.parse_attrs()?
        } else {
            Vec::new()
        };
        let tag = match self.peek()?.kind {
            TokenKind::Ident { .. } => Some(self.parse_ident()?),
            _ => None,
        };
        // A `:` only introduces a fixed underlying type when a type follows
        // it; otherwise it belongs to the enclosing context (the separator
        // of a `_Generic` association, `enum E: expr`).
        let fixed_colon = self.at(TokenKind::Punct(Punct::Colon))
            && self.peek2().is_some_and(|tok| {
                matches!(tok.kind, TokenKind::Kw(Kw::attribute)) || self.is_type_start(&tok.kind)
            });
        let fixed = if fixed_colon && self.eat(TokenKind::Punct(Punct::Colon)) {
            let (_, _, fixed_base, _, _, _) = self.parse_type_specifiers(false, false)?;
            match fixed_base {
                ParsedBase::Type(CType::Int(i)) => Some(i),
                _ => return Err(self.error_at(lo, "invalid `enum` underlying type")),
            }
        } else {
            None
        };
        let enumerators = if self.at(TokenKind::Punct(Punct::LBrace)) {
            let list = self.nested("enum", |p| {
                p.consume_expect(TokenKind::Punct(Punct::LBrace))?;
                let mut list = Vec::new();
                loop {
                    if p.eat(TokenKind::Punct(Punct::RBrace)) {
                        break;
                    }
                    let elo = p.cursor;
                    let name = p.parse_ident()?;
                    let attrs = p.parse_attrs()?;
                    let value = if p.eat(TokenKind::Punct(Punct::Eq)) {
                        Some(p.parse_cond()?)
                    } else {
                        None
                    };
                    p.bind_name(&name, false);
                    list.push(Enumerator { name, value, attrs, span: p.spanned(elo) });
                    if p.eat(TokenKind::Punct(Punct::Comma)) {
                        continue;
                    }
                    p.consume_expect(TokenKind::Punct(Punct::RBrace))?;
                    break;
                }
                Ok(list)
            })?;
            Some(RefCell::new(list))
        } else if tag.is_none() {
            return Err(self.error("unnamed enumeration must be a definition"));
        } else {
            None
        };
        let id = self.next_enum;
        self.next_enum += 1;
        Ok(Rc::new(EnumSpec {
            id,
            tag,
            fixed,
            enumerators,
            attrs,
            span: self.spanned(lo),
        }))
    }

    /// `{ member-declaration-list }` (N3220 6.7.3.2): member declarations,
    /// each a specifier run and declarators that may carry `: width`, or a
    /// `_Static_assert`.
    fn parse_member_decls(&mut self) -> Result<Vec<MemberDecl>> {
        self.consume_expect(TokenKind::Punct(Punct::LBrace))?;
        let mut members = Vec::new();
        while !self.eat(TokenKind::Punct(Punct::RBrace)) {
            let lo = self.cursor;
            // GNU `__extension__` before a member declaration changes nothing
            // but the pedantic warnings of its specifiers
            let mut extension = false;
            while self.eat(TokenKind::Kw(Kw::extension)) {
                extension = true;
            }
            if self.at(TokenKind::Kw(Kw::static_assert)) {
                let (expr, message) = self.parse_static_assert()?;
                members.push(MemberDecl::StaticAssert { expr, message, span: self.spanned(lo) });
                continue;
            }
            if !self.is_type_start(&self.peek()?.kind) && !self.at_attr_start() {
                return Err(self.error("expected a member declaration"));
            }
            // Member names live in the record's own name space (6.2.3), so
            // they are never bound in the lexer-hack scopes: `T T;` declares
            // a member `T` and leaves the typedef `T` visible.
            self.extension += usize::from(extension);
            let specs = self.parse_type_specifiers(false, true);
            self.extension -= usize::from(extension);
            let (_, _, base_ty, quals, spec_attrs, mut aligns) = specs?;
            // One `alignas` run serves every declarator of this member
            // declaration: the first field carries the specs, the rest
            // share their resolved value by group.
            let align_group = (!aligns.is_empty()).then(|| {
                let group = self.next_align_group;
                self.next_align_group += 1;
                group
            });
            let base = qualified_base(quals, base_ty);
            // specifiers alone: an anonymous member, or a nested tag declaration
            if self.eat(TokenKind::Punct(Punct::SemiColon)) {
                let ty = ParsedType { base, derived: Vec::new(), attrs: spec_attrs };
                let span = self.spanned(lo);
                let attrs = Vec::new();
                members.push(MemberDecl::Field {
                    ty,
                    name: None,
                    bits: None,
                    attrs,
                    aligns,
                    align_group,
                    span,
                });
                continue;
            }
            loop {
                let item_lo = self.cursor;
                let (name, derived, mut attrs) = if self.at(TokenKind::Punct(Punct::Colon)) {
                    (None, Vec::new(), Vec::new())
                } else {
                    self.parse_declarator(Naming::Required)?
                };
                self.pending_asm = None;
                let bits = if self.eat(TokenKind::Punct(Punct::Colon)) {
                    Some(self.parse_cond()?)
                } else {
                    None
                };
                if self.at_attr_start() {
                    attrs.extend(self.parse_attrs()?);
                }
                self.reject_tbd_syntax()?;
                members.push(MemberDecl::Field {
                    ty: ParsedType { base: base.clone(), derived, attrs: spec_attrs.clone() },
                    name,
                    bits,
                    attrs,
                    aligns: std::mem::take(&mut aligns),
                    align_group,
                    span: self.spanned(item_lo),
                });
                if !self.eat(TokenKind::Punct(Punct::Comma)) {
                    break;
                }
            }
            self.consume_expect(TokenKind::Punct(Punct::SemiColon))?;
        }
        Ok(members)
    }

    /// A declarator (6.7.6) — or, under `Naming::Abstract`, an abstract one
    /// (6.7.7) — as its name and its derivations, outermost first. The
    /// grammar nests inside out: a declarator is `*`s, then a name or a
    /// parenthesized declarator, then `[size]`/`(params)` suffixes. The
    /// suffixes bind tighter than the `*`s and the parenthesized part binds
    /// tightest, so the derivations read: the inner declarator's, then the
    /// suffixes left to right, then one `Ptr` per `*`.
    fn parse_declarator(
        &mut self,
        naming: Naming,
    ) -> Result<(Option<String>, Vec<Derived>, Vec<Attr>)> {
        // Each derivation is one level of the declared type, so it counts as a
        // nesting level, and the levels stay open while anything nested in
        // them (an inner declarator, a parameter's) is parsed. A parenthesized
        // declarator is a level of its own only when no `*` already counted
        // one: `(*(*p))` nests as deep as `**p`.
        let base = self.depth;
        let mut ptrs: Vec<(Quals, bool, Vec<Attr>)> = Vec::new();
        // Attributes before a `*` (`int (__attribute__((x)) *)p`, in a
        // named or abstract declarator alike) ride with that pointer.
        let mut pending_attrs: Vec<Attr> = Vec::new();
        while self.at(TokenKind::Punct(Punct::Star)) || self.at_attr_start() {
            if self.at_attr_start() {
                pending_attrs.extend(self.parse_attrs()?);
                continue;
            }
            self.deepen("declarator", 1)?;
            self.consume(1);
            let (quals, atomic) = self.parse_ptr_quals();
            let mut pattrs = std::mem::take(&mut pending_attrs);
            pattrs.extend(self.parse_attrs()?);
            ptrs.push((quals, atomic, pattrs));
        }
        self.reject_tbd_syntax()?;
        // Attributes between the `*`s/name and the declarator proper
        // (`int * [[maybe_unused]] p`) ride with the last pointer, or as
        // trailing attributes when there is no pointer.
        let mut trailing: Vec<Attr> = Vec::new();
        if !pending_attrs.is_empty() {
            match ptrs.last_mut() {
                Some((_, _, pattrs)) => pattrs.extend(pending_attrs),
                None => trailing.extend(pending_attrs),
            }
        }
        let (name, mut derived, inner_trailing) = if self.nested_declarator(naming) {
            if ptrs.is_empty() {
                self.deepen("declarator", 1)?;
            }
            self.consume(1);
            let inner = self.parse_declarator(naming)?;
            self.consume_expect(TokenKind::Punct(Punct::RParen))?;
            inner
        } else if naming != Naming::Abstract && matches!(self.peek()?.kind, TokenKind::Ident { .. })
        {
            (Some(self.parse_ident()?), Vec::new(), Vec::new())
        } else if naming == Naming::Required {
            return Err(self.error("expected an identifier"));
        } else {
            (None, Vec::new(), Vec::new())
        };
        trailing.extend(inner_trailing);
        self.deepen("declarator", derived.len())?;
        loop {
            // GNU asm label after a declarator suffix (`name(...) __asm__("x")`):
            // parsed here and taken by the owning declaration parser (see
            // `pending_asm`); glibc's redirect declarations spell it so.
            if self.at(TokenKind::Kw(Kw::asm)) {
                self.consume(1);
                self.consume_expect(TokenKind::Punct(Punct::LParen))?;
                let label = match self.peek()?.kind.clone() {
                    TokenKind::StrLit { value, enc: StrEnc::Plain } => {
                        // GCC treats the asm label as a NUL-terminated C string,
                        // taking everything up to the first NUL byte.
                        let bytes = match value.iter().position(|&b| b == 0) {
                            Some(nul) => &value[..nul],
                            None => &value[..],
                        };
                        String::from_utf8_lossy(bytes).into_owned()
                    }
                    _ => return Err(self.error("expected a string literal in asm label")),
                };
                if label.is_empty() {
                    return Err(self.error("asm label cannot be empty"));
                }
                self.consume(1);
                self.consume_expect(TokenKind::Punct(Punct::RParen))?;
                self.pending_asm = Some(label);
                continue;
            }
            self.reject_tbd_syntax()?;
            if self.at_attr_start() {
                // Attributes after the name (or a parenthesised declarator)
                // and before a suffix: they apply to the declared entity.
                trailing.extend(self.parse_attrs()?);
                continue;
            }
            let lo = self.cursor;
            if self.at(TokenKind::Punct(Punct::LBracket)) {
                self.deepen("declarator", 1)?;
                self.consume(1);
                let dim_attrs = self.parse_attrs()?;
                // `[static 3]`, `[const]`, `[restrict static 3]`: a run of
                // type qualifiers and at most one `static`, in either order
                // (gcc and clang accept `static` after the qualifiers too);
                // sema decides where this is legal (6.7.6.3p7)
                let mut quals = Quals::NONE;
                let mut atomic = false;
                let mut is_static = false;
                loop {
                    let (q, a) = self.parse_ptr_quals();
                    quals |= q;
                    atomic |= a;
                    if !is_static && self.at(TokenKind::Kw(Kw::_static)) {
                        is_static = true;
                        self.consume(1);
                        continue;
                    }
                    break;
                }
                // the sizes stay unfolded for sema, which also decides where
                // a size may be omitted, and where `[*]` may stand for one
                let star = self.at(TokenKind::Punct(Punct::Star))
                    && self
                        .peek2()
                        .is_some_and(|t| t.kind == TokenKind::Punct(Punct::RBracket));
                let size = if star {
                    self.consume(1);
                    None
                } else if self.at(TokenKind::Punct(Punct::RBracket)) {
                    None
                } else {
                    Some(self.parse_assign()?)
                };
                self.consume_expect(TokenKind::Punct(Punct::RBracket))?;
                // a standard attribute after `]` appertains to the array
                // type (6.7.6.2p1); a GNU one, as in gcc, to the declared
                // entity, like those after the name (taken above)
                let mut after = dim_attrs;
                while self.at_c23_attr_start() {
                    after.extend(self.parse_c23_attr_seq()?);
                }
                derived.push(Derived::Array(ArrayDim {
                    size,
                    star,
                    quals,
                    atomic,
                    is_static,
                    attrs: after,
                    span: self.spanned(lo),
                }));
            } else if self.at(TokenKind::Punct(Punct::LParen)) {
                self.deepen("declarator", 1)?;
                let (params, varargs, kr_names) = self.parse_params()?;
                // `( )`: nothing between the parentheses
                let empty_parens = self.cursor - lo == 2;
                let func_attrs = self.parse_attrs()?;
                derived.push(Derived::Func {
                    params,
                    varargs,
                    empty_parens,
                    kr_names,
                    attrs: func_attrs,
                    span: self.spanned(lo),
                });
            } else {
                break;
            }
        }
        // The `*` nearest the name is outermost, so the stars, written
        // left-to-right, become derivations right-to-left: in
        // `*const *volatile p` the volatile pointer is `p` itself.
        derived.extend(
            ptrs.into_iter()
                .rev()
                .map(|(q, atomic, a)| Derived::Ptr(q, atomic, a)),
        );
        self.depth = base;
        Ok((name, derived, trailing))
    }

    /// A run of type qualifiers after a `*` or inside `[...]` (6.7.4): any of
    /// `const`/`volatile`/`restrict`/`_Atomic`, in any order, repeated.
    fn parse_ptr_quals(&mut self) -> (Quals, bool) {
        let mut quals = Quals::NONE;
        let mut atomic = false;
        loop {
            match self.peek().map(|t| &t.kind) {
                Ok(TokenKind::Kw(Kw::_const)) => quals |= Quals::CONST,
                Ok(TokenKind::Kw(Kw::volatile)) => quals |= Quals::VOLATILE,
                Ok(TokenKind::Kw(Kw::restrict)) => quals |= Quals::RESTRICT,
                Ok(TokenKind::Kw(Kw::_Atomic)) => atomic = true,
                _ => break,
            }
            self.consume(1);
        }
        (quals, atomic)
    }

    /// Does a `(` here open a parenthesized declarator rather than a
    /// function suffix? Where a name is required it must; elsewhere it does
    /// iff what follows can only begin a declarator — a `*`, a nested `(` or
    /// a `[`, or (where names are allowed) an identifier. Anything else, such
    /// as a type specifier or `)`, is a parameter list: `int (int)`.
    fn nested_declarator(&self, naming: Naming) -> bool {
        if !self.at(TokenKind::Punct(Punct::LParen)) {
            return false;
        }
        if naming == Naming::Required {
            return true;
        }
        match self.peek2().map(|t| &t.kind) {
            Some(TokenKind::Punct(Punct::Star | Punct::LParen)) => true,
            Some(TokenKind::Punct(Punct::LBracket)) => {
                // a lone `[` opens an array declarator; `[[` opens an
                // attribute run, judged by what follows it (below)
                let c23_attr = matches!(
                    self.tokens.get(self.cursor + 2).map(|t| &t.kind),
                    Some(TokenKind::Punct(Punct::LBracket))
                );
                !c23_attr || self.attr_then_declarator_start(naming)
            }
            // Attributes may also introduce the nested declarator
            // (`(__attribute__((x)) *)`, `([[x]] *)`): they open one iff
            // what follows the attribute run can only begin a declarator,
            // so a parameter list opening with an attribute before its
            // type (`int (__attribute__((x)) int)`) stays a parameter list.
            Some(TokenKind::Kw(Kw::attribute)) => self.attr_then_declarator_start(naming),
            // an identifier here is a nested declarator's name only when it
            // does not name a type: `int (T)` with `T` a typedef is a
            // function declarator whose parameter has type `T`, not a
            // parenthesized declarator naming the parameter `T`
            Some(TokenKind::Ident { value }) => {
                naming == Naming::Optional && !self.is_typedef_name(value)
            }
            _ => false,
        }
    }

    // Does the attribute run at the token after the `(` here end at a
    // token that can only begin a declarator (`*`, `(`, `[`, or a
    // non-type identifier where names are allowed)? Skips whole GNU
    // `__attribute__((...))` / C23 `[[...]]` sequences by balancing.
    fn attr_then_declarator_start(&self, naming: Naming) -> bool {
        let at = |i: usize, kind: &TokenKind| matches!(self.tokens.get(i), Some(tok) if tok.kind == *kind);
        let mut i = self.cursor + 1;
        loop {
            if at(i, &TokenKind::Kw(Kw::attribute)) {
                i += 1;
                if !at(i, &TokenKind::Punct(Punct::LParen)) {
                    return false;
                }
                let mut depth = 0usize;
                while let Some(tok) = self.tokens.get(i) {
                    match tok.kind {
                        TokenKind::Punct(Punct::LParen) => depth += 1,
                        TokenKind::Punct(Punct::RParen) => {
                            depth -= 1;
                            i += 1;
                            if depth == 0 {
                                break;
                            }
                            continue;
                        }
                        _ => {}
                    }
                    i += 1;
                }
                if depth != 0 {
                    return false;
                }
            } else if at(i, &TokenKind::Punct(Punct::LBracket))
                && at(i + 1, &TokenKind::Punct(Punct::LBracket))
            {
                i += 2;
                let mut closed = false;
                while let Some(tok) = self.tokens.get(i) {
                    if tok.kind == TokenKind::Punct(Punct::RBracket)
                        && at(i + 1, &TokenKind::Punct(Punct::RBracket))
                    {
                        i += 2;
                        closed = true;
                        break;
                    }
                    i += 1;
                }
                if !closed {
                    return false;
                }
            } else {
                break;
            }
        }
        match self.tokens.get(i).map(|t| &t.kind) {
            Some(TokenKind::Punct(Punct::Star | Punct::LParen | Punct::LBracket)) => true,
            Some(TokenKind::Ident { value }) => {
                naming == Naming::Optional && !self.is_typedef_name(value)
            }
            _ => false,
        }
    }

    /// A type name (6.7.7) — specifiers and an abstract declarator, as in a
    /// cast — returned as a `ParsedType`.
    /// Does the `(` at the cursor open a type name rather than a
    /// parenthesised expression? A GNU attribute may introduce one
    /// (`sizeof(__attribute__((unused)) int)`); a C23 `[[...]]` there is
    /// an error in gcc, so it does not count.
    fn type_name_ahead(&self) -> bool {
        match self.peek2().map(|t| &t.kind) {
            Some(TokenKind::Kw(Kw::attribute)) => true,
            // C23 compound literals may carry `static`, `constexpr`, `register`,
            // or `thread_local`
            Some(TokenKind::Kw(Kw::_static | Kw::constexpr | Kw::thread_local | Kw::register)) => {
                true
            }
            Some(kind) => self.is_type_start(kind),
            None => false,
        }
    }

    fn parse_type_name(&mut self) -> Result<ParsedType> {
        Ok(self.parse_type_name_storage(false)?.0)
    }

    // A type name plus any storage-class specifier in its run, when the
    // caller allows one (only a compound literal's type name may carry
    // one, and only in C23; sema checks the mode)
    fn parse_type_name_storage(
        &mut self,
        allow_storage: bool,
    ) -> Result<(ParsedType, StorageSpecs)> {
        if self.at_c23_attr_start() {
            return Err(self.error("expected a type specifier"));
        }
        let lo = self.cursor;
        let (storage, func_specs, base_ty, quals, spec_attrs, _) =
            self.parse_type_specifiers(allow_storage, false)?;
        if allow_storage {
            // only a compound literal's `static`/`constexpr` may join the
            // type name; other storage and function specifiers keep the
            // errors a plain type name gives them
            if func_specs.inline || func_specs.noreturn {
                return Err(self.error_at(lo, "function specifier in a type name"));
            }
            let invalid = match storage.class {
                None => matches!(base_ty, ParsedBase::Auto(_) | ParsedBase::GnuAuto { .. }),
                Some(StorageClass::Static | StorageClass::Register) => false,
                Some(_) => true,
            };
            if invalid {
                return Err(self.error_at(lo, "storage class specifier in a type name"));
            }
        }
        let base = qualified_base(quals, base_ty);
        let (_, derived, trailing) = self.parse_declarator(Naming::Abstract)?;
        self.pending_asm = None;
        let mut attrs = spec_attrs;
        attrs.extend(trailing);
        Ok((ParsedType { base, derived, attrs }, storage))
    }

    fn parse_ident(&mut self) -> Result<String> {
        let tok = self.peek()?;
        let TokenKind::Ident { value } = &tok.kind else {
            return Err(self.error("expected an identifier"));
        };
        let value = value.clone();
        self.consume(1);
        Ok(value)
    }

    /// A parameter list: `()`, `(void)`, comma-separated parameter
    /// declarations (names are optional, including in definitions), an
    /// old-style identifier list, optionally ending in `...`. Returns
    /// `(params, varargs, kr_names)`; `params` is empty for a K&R list.
    fn parse_params(&mut self) -> Result<(Vec<Param>, bool, Vec<(String, Span)>)> {
        // A prototype scope (6.2.1p4): parameter names are ordinary
        // identifiers visible to later parameters (shadowing any outer
        // typedef of the same name), and the scope ends with this parameter
        // list — a definition re-enters it for its body in `parse_ext_decl`.
        self.push_scope();
        self.consume_expect(TokenKind::Punct(Punct::LParen))?;

        // `()` — no parameters; whether it is a prototype is sema's call.
        if self.eat(TokenKind::Punct(Punct::RParen)) {
            self.pop_scope();
            return Ok((Vec::new(), false, Vec::new()));
        }
        // An identifier list (C17 6.7.6.3p3): bare identifiers that name no
        // type — a typedef name instead starts an abstract parameter
        // declaration of that type. Only an old-style definition head may
        // carry one; sema rejects it everywhere else.
        if matches!(&self.peek()?.kind, TokenKind::Ident { value } if !self.is_typedef_name(value) && floatn_base(value).is_none())
            && matches!(
                self.peek2().map(|t| &t.kind),
                Some(TokenKind::Punct(Punct::Comma | Punct::RParen))
            )
        {
            let mut names = Vec::new();
            loop {
                let tok = self.peek()?.clone();
                let TokenKind::Ident { value } = &tok.kind else {
                    return Err(self.error("expected an identifier"));
                };
                let value = value.clone();
                self.bind_name(&value, false);
                names.push((value, tok.span.clone()));
                self.consume(1);
                if !self.eat(TokenKind::Punct(Punct::Comma)) {
                    break;
                }
                if !matches!(&self.peek()?.kind, TokenKind::Ident { .. }) {
                    return Err(self.error("expected an identifier"));
                }
            }
            self.consume_expect(TokenKind::Punct(Punct::RParen))?;
            self.pop_scope();
            return Ok((Vec::new(), false, names));
        }
        // `(void)` — an explicit empty parameter list.
        if self.at(TokenKind::Kw(Kw::void))
            && matches!(
                self.peek2().map(|t| &t.kind),
                Some(TokenKind::Punct(Punct::RParen))
            )
        {
            self.consume(2); // `void` `)`
            self.pop_scope();
            return Ok((Vec::new(), false, Vec::new()));
        }

        let mut params = Vec::new();
        let mut varargs = false;
        loop {
            // `...` ends the list (6.7.6.3p1); C23 allows it alone, which gcc
            // accepts in every mode.
            if self.eat(TokenKind::Punct(Punct::Ellipsis)) {
                varargs = true;
                break;
            }
            let lo = self.cursor;
            let (storage, func_specs, base_ty, quals, spec_attrs, aligns) =
                self.parse_type_specifiers(true, true)?;
            if matches!(base_ty, ParsedBase::Auto(_) | ParsedBase::GnuAuto { .. }) {
                return Err(self.error("`auto` type inference is not allowed on a parameter"));
            }
            if let Some(first) = aligns.first() {
                return Err(first
                    .span
                    .clone()
                    .into_error(anyhow!("alignment specifier is not allowed on a parameter")));
            }
            let base = qualified_base(quals, base_ty);
            let (name, derived, trailing_attrs) = self.parse_declarator(Naming::Optional)?;
            self.pending_asm = None;
            // The parameter's declarator is complete, so a name it declares
            // shadows any outer typedef for the parameters that follow.
            if let Some(param_name) = &name {
                self.bind_name(param_name, false);
            }
            params.push(Param {
                ty: ParsedType { base, derived, attrs: spec_attrs },
                name,
                storage,
                attrs: trailing_attrs,
                func_specs,
                span: self.spanned(lo),
            });
            if !self.eat(TokenKind::Punct(Punct::Comma)) {
                break;
            }
        }
        self.consume_expect(TokenKind::Punct(Punct::RParen))?;
        self.pop_scope();
        Ok((params, varargs, Vec::new()))
    }

    // ----- statements (FE-16 / FE-17) --------------------------------------

    /// A block item (6.8.2): a declaration, label, or statement. Only compound-
    /// statement bodies contain declarations; a branch/loop body is a plain
    /// statement, which is why `parse_stmt` itself rejects them.
    fn parse_block_item(&mut self) -> Result<Stmt> {
        if self.at(TokenKind::Kw(Kw::static_assert)) {
            let lo = self.cursor;
            let (expr, message) = self.parse_static_assert()?;
            return Ok(Stmt {
                kind: StmtKind::StaticAssert { expr, message },
                attrs: Vec::new(),
                span: self.spanned(lo),
            });
        }
        if self.at_attr_start() {
            // Attributes may introduce a declaration, a statement, or stand
            // alone as an attribute declaration: peek past them to tell.
            let save = self.cursor;
            let attrs = self.parse_attrs()?;
            if self.eat(TokenKind::Punct(Punct::SemiColon)) {
                return Ok(Stmt { kind: StmtKind::AttrDecl, attrs, span: self.spanned(save) });
            }
            // a typedef-named label (`[[maybe_unused]] T:`) is a label, not
            // a declaration — labels are their own namespace
            let is_decl = !self.at_named_label() && self.at_decl_start();
            self.cursor = save;
            if is_decl {
                return self.parse_decl(DeclContext::Block);
            }
        }
        // a label may share a typedef name's spelling — labels live in
        // their own namespace, so `T:` is a label even while `T` names a type
        if !self.at_named_label() && self.at_decl_start() {
            return self.parse_decl(DeclContext::Block);
        }
        self.nested("statement", |p| p.parse_stmt_context(true))
    }

    fn parse_decl(&mut self, context: DeclContext) -> Result<Stmt> {
        let lo = self.cursor;
        let decl = self.parse_decl_or_def(lo, context)?;
        let (kind, attrs) = match decl.kind {
            ExtDeclKind::TagDecl(spec, attrs) => (StmtKind::TagDecl(spec), attrs),
            ExtDeclKind::EnumDecl(spec, attrs) => (StmtKind::EnumDecl(spec), attrs),
            ExtDeclKind::Decl(decls, aligns) => (StmtKind::Decl(decls, aligns), Vec::new()),
            ExtDeclKind::FuncDef { header, body, .. } => (
                StmtKind::NestedFunc {
                    header: Box::new(header),
                    body: Box::new(body),
                    extension: self.extension > 0
                        || self.tokens[lo].kind == TokenKind::Kw(Kw::extension),
                },
                Vec::new(),
            ),
            _ => unreachable!("declaration or function definition"),
        };
        Ok(Stmt { kind, attrs, span: decl.span })
    }

    fn parse_stmt(&mut self) -> Result<Stmt> {
        self.nested("statement", |p| p.parse_stmt_context(false))
    }

    fn parse_label(&mut self, kind: LabelKind, block_item: bool) -> Result<StmtKind> {
        self.consume_expect(TokenKind::Punct(Punct::Colon))?;
        let body = if block_item {
            None
        } else {
            Some(Box::new(self.parse_stmt()?))
        };
        Ok(StmtKind::Label { kind, body })
    }

    fn parse_stmt_context(&mut self, block_item: bool) -> Result<Stmt> {
        let lo = self.cursor;
        if self.at_attr_start() {
            // `[[fallthrough]];` stands alone; any other attributes belong
            // to the statement that follows (labels included).
            let attrs = self.parse_attrs()?;
            if self.eat(TokenKind::Punct(Punct::SemiColon)) {
                return Ok(Stmt { kind: StmtKind::AttrDecl, attrs, span: self.spanned(lo) });
            }
            let mut stmt = self.parse_stmt_context(block_item)?;
            let span = self.tokens[lo].span.union(&stmt.span);
            let mut all = attrs;
            all.extend(std::mem::take(&mut stmt.attrs));
            stmt.attrs = all;
            stmt.span = span;
            return Ok(stmt);
        }
        let kind = match &self.peek()?.kind {
            TokenKind::Kw(Kw::_return) => {
                self.consume(1);
                if self.eat(TokenKind::Punct(Punct::SemiColon)) {
                    StmtKind::Return(None)
                } else {
                    let expr = self.parse_expr()?;
                    self.consume_expect(TokenKind::Punct(Punct::SemiColon))?;
                    StmtKind::Return(Some(expr))
                }
            }
            TokenKind::Punct(Punct::SemiColon) => {
                self.consume(1);
                StmtKind::Empty
            }
            // a nested block builds its own spanned `Stmt`
            TokenKind::Punct(Punct::LBrace) => return self.parse_comp_stmt(),
            TokenKind::Kw(Kw::_if) => return self.parse_if(),
            TokenKind::Kw(Kw::_while) => return self.parse_while(),
            TokenKind::Kw(Kw::_for) => return self.parse_for(),
            TokenKind::Kw(Kw::_do) => return self.parse_do_while(),
            TokenKind::Kw(Kw::switch) => return self.parse_switch(),
            // `case constant-expression : statement` — the label is a
            // conditional-expression (6.6), so no comma/assignment at top level.
            TokenKind::Kw(Kw::case) => {
                self.consume(1);
                let value = self.parse_cond()?;
                let kind = if self.eat(TokenKind::Punct(Punct::Ellipsis)) {
                    let hi = self.parse_cond()?;
                    LabelKind::CaseRange(value, hi)
                } else {
                    LabelKind::Case(value)
                };
                self.parse_label(kind, block_item)?
            }
            TokenKind::Kw(Kw::default) => {
                self.consume(1);
                self.parse_label(LabelKind::Default, block_item)?
            }
            TokenKind::Kw(Kw::_break) => {
                self.consume(1);
                self.consume_expect(TokenKind::Punct(Punct::SemiColon))?;
                StmtKind::Break
            }
            TokenKind::Kw(Kw::_continue) => {
                self.consume(1);
                self.consume_expect(TokenKind::Punct(Punct::SemiColon))?;
                StmtKind::Continue
            }
            TokenKind::Kw(Kw::goto) => {
                self.consume(1);
                if self.eat(TokenKind::Punct(Punct::Star)) {
                    let target = self.parse_expr()?;
                    self.consume_expect(TokenKind::Punct(Punct::SemiColon))?;
                    StmtKind::ComputedGoto(target)
                } else {
                    let label = self.parse_ident()?;
                    self.consume_expect(TokenKind::Punct(Punct::SemiColon))?;
                    let id = self.next_label;
                    self.next_label += 1;
                    StmtKind::Goto { label, id }
                }
            }
            TokenKind::Kw(Kw::asm) => return self.parse_asm_stmt(),
            // a labeled statement `ident : stmt`, told apart from an expression
            // statement by the `:` that follows the identifier (6.8.1).
            TokenKind::Ident { .. }
                if matches!(
                    self.peek2().map(|t| &t.kind),
                    Some(TokenKind::Punct(Punct::Colon))
                ) =>
            {
                let name = self.parse_ident()?;
                let id = self.next_label;
                self.next_label += 1;
                self.parse_label(LabelKind::Named { name, id }, block_item)?
            }
            // a declaration is a block item, not a statement (6.8.2), so it
            // cannot be the branch of an `if` — C requires the braces.
            k if self.is_type_start(k) => {
                return Err(self.error("a declaration is not a statement; wrap it in `{ }`"));
            }
            // control flow, labels, ... are later items; everything else is an
            // expression statement: `expr ;`
            _ => {
                let expr = self.parse_expr()?;
                self.consume_expect(TokenKind::Punct(Punct::SemiColon))?;
                StmtKind::Expr(expr)
            }
        };

        Ok(Stmt { kind, attrs: Vec::new(), span: self.spanned(lo) })
    }

    fn parse_comp_stmt(&mut self) -> Result<Stmt> {
        let lo = self.cursor;
        self.consume_expect(TokenKind::Punct(Punct::LBrace))?;
        self.push_scope();
        let mut stmts = Vec::new();
        // GNU local-label declarations head a block (gcc rejects them
        // after any other declaration or statement).
        while self.at(TokenKind::Kw(Kw::label)) {
            let dlo = self.cursor;
            self.consume(1);
            let mut names = Vec::new();
            loop {
                let nlo = self.cursor;
                let name = self.parse_ident()?;
                names.push((name, self.tokens[nlo].span.clone()));
                if !self.eat(TokenKind::Punct(Punct::Comma)) {
                    break;
                }
            }
            self.consume_expect(TokenKind::Punct(Punct::SemiColon))?;
            stmts.push(Stmt {
                kind: StmtKind::LocalLabels(names),
                attrs: Vec::new(),
                span: self.spanned(dlo),
            });
        }
        while let Ok(tok) = self.peek()
            && tok.kind != TokenKind::Punct(Punct::RBrace)
        {
            if let Some((enabled, span)) = self.fenv_pragma() {
                stmts.push(Stmt { kind: StmtKind::FenvAccess(enabled), attrs: Vec::new(), span });
            }
            stmts.push(self.parse_block_item()?);
        }
        self.fenv_pragma();
        self.pop_scope();
        self.consume_expect(TokenKind::Punct(Punct::RBrace))?;
        Ok(Stmt {
            kind: StmtKind::Compound(stmts),
            attrs: Vec::new(),
            span: self.spanned(lo),
        })
    }

    /// `if ( expr ) stmt [ else stmt ]`. The `else` binds to the nearest `if`,
    /// which falls out of parsing the branch as a single statement.
    fn parse_if(&mut self) -> Result<Stmt> {
        let lo = self.cursor;
        self.consume(1); // `if`
        self.consume_expect(TokenKind::Punct(Punct::LParen))?;
        let cond = self.parse_expr()?;
        self.consume_expect(TokenKind::Punct(Punct::RParen))?;
        let then = Box::new(self.parse_stmt()?);
        let els = if self.eat(TokenKind::Kw(Kw::_else)) {
            Some(Box::new(self.parse_stmt()?))
        } else {
            None
        };
        Ok(Stmt {
            kind: StmtKind::If { cond, then, els },
            attrs: Vec::new(),
            span: self.spanned(lo),
        })
    }

    /// `for ( init ; cond ; step ) stmt` — each clause may be empty; `init`
    /// may also be a declaration (6.8.5.3), whose scope is the whole loop.
    fn parse_for(&mut self) -> Result<Stmt> {
        let lo = self.cursor;
        self.consume(1); // `for`
        self.consume_expect(TokenKind::Punct(Punct::LParen))?;
        // the `for` scope (6.8.5.3) encloses init, cond, step, and body:
        // a name declared in the init clause — typedef included — is
        // visible through all of them and nowhere past the loop
        self.push_scope();

        let init = if self.eat(TokenKind::Punct(Punct::SemiColon)) {
            None
        } else if self.at(TokenKind::Kw(Kw::static_assert)) {
            // a `_Static_assert` declaration (6.7.12) as the init clause;
            // `parse_static_assert` consumes its own `;`
            let lo = self.cursor;
            let (expr, message) = self.parse_static_assert()?;
            Some(Box::new(Stmt {
                kind: StmtKind::StaticAssert { expr, message },
                attrs: Vec::new(),
                span: self.spanned(lo),
            }))
        } else if self.at_attr_start() {
            let save = self.cursor;
            let attrs = self.parse_attrs()?;
            if self.eat(TokenKind::Punct(Punct::SemiColon)) {
                Some(Box::new(Stmt {
                    kind: StmtKind::AttrDecl,
                    attrs,
                    span: self.spanned(save),
                }))
            } else if self.at_decl_start() {
                self.cursor = save;
                Some(Box::new(self.parse_decl(DeclContext::ForInit)?))
            } else {
                let expr = self.parse_expr()?;
                self.consume_expect(TokenKind::Punct(Punct::SemiColon))?;
                let span = expr.span.clone();
                Some(Box::new(Stmt { kind: StmtKind::Expr(expr), attrs, span }))
            }
        } else if self.at_decl_start() {
            // a declaration consumes its own `;`
            Some(Box::new(self.parse_decl(DeclContext::ForInit)?))
        } else {
            let expr = self.parse_expr()?;
            self.consume_expect(TokenKind::Punct(Punct::SemiColon))?;
            let span = expr.span.clone();
            Some(Box::new(Stmt {
                kind: StmtKind::Expr(expr),
                attrs: Vec::new(),
                span,
            }))
        };

        let cond = if self.at(TokenKind::Punct(Punct::SemiColon)) {
            None
        } else {
            Some(self.parse_expr()?)
        };
        self.consume_expect(TokenKind::Punct(Punct::SemiColon))?;

        let step = if self.at(TokenKind::Punct(Punct::RParen)) {
            None
        } else {
            Some(self.parse_expr()?)
        };
        self.consume_expect(TokenKind::Punct(Punct::RParen))?;

        let body = Box::new(self.parse_stmt()?);
        self.pop_scope();
        Ok(Stmt {
            kind: StmtKind::For { init, cond, step, body },
            attrs: Vec::new(),
            span: self.spanned(lo),
        })
    }

    /// `while ( expr ) stmt`
    fn parse_while(&mut self) -> Result<Stmt> {
        let lo = self.cursor;
        self.consume(1); // `while`
        self.consume_expect(TokenKind::Punct(Punct::LParen))?;
        let cond = self.parse_expr()?;
        self.consume_expect(TokenKind::Punct(Punct::RParen))?;
        let body = Box::new(self.parse_stmt()?);
        Ok(Stmt {
            kind: StmtKind::While { cond, body },
            attrs: Vec::new(),
            span: self.spanned(lo),
        })
    }

    /// `switch ( expr ) stmt` — the body is usually a compound holding the
    /// `case`/`default` labels; they parse as ordinary labeled statements
    /// (anywhere a statement is legal) and sema binds them to this switch.
    fn parse_switch(&mut self) -> Result<Stmt> {
        let lo = self.cursor;
        self.consume(1); // `switch`
        self.consume_expect(TokenKind::Punct(Punct::LParen))?;
        let disc = self.parse_expr()?;
        self.consume_expect(TokenKind::Punct(Punct::RParen))?;
        let body = Box::new(self.parse_stmt()?);
        Ok(Stmt {
            kind: StmtKind::Switch { disc, body },
            attrs: Vec::new(),
            span: self.spanned(lo),
        })
    }

    /// `do stmt while ( expr ) ;` — the body runs once before the first test.
    fn parse_do_while(&mut self) -> Result<Stmt> {
        let lo = self.cursor;
        self.consume(1); // `do`
        let body = Box::new(self.parse_stmt()?);
        self.consume_expect(TokenKind::Kw(Kw::_while))?;
        self.consume_expect(TokenKind::Punct(Punct::LParen))?;
        let cond = self.parse_expr()?;
        self.consume_expect(TokenKind::Punct(Punct::RParen))?;
        self.consume_expect(TokenKind::Punct(Punct::SemiColon))?;
        Ok(Stmt {
            kind: StmtKind::DoWhile { body, cond },
            attrs: Vec::new(),
            span: self.spanned(lo),
        })
    }

    // ----- expression tower (FE-19) ----------------------------------------
    //
    // Each level calls the next-tighter one; the wired subset is integer
    // literals, parentheses, unary minus, and `+ - * / %`. Every other level is
    // a passthrough or a TBD arm, so later batches widen without reshaping.

    /// `parse_expr = comma` — the comma operator (6.5.17), left-associative.
    /// A call's arguments and a declarator's initializer parse at assignment
    /// precedence, so their `,`s stay separators; only a full-expression
    /// context (a `for` clause, `return`, an expression statement) folds here.
    fn parse_expr(&mut self) -> Result<Expr> {
        // a left-nested fold: each operator nests the whole chain one deeper
        let base = self.depth;
        let mut lhs = self.parse_assign()?;
        while self.at(TokenKind::Punct(Punct::Comma)) {
            self.deepen("expression", 1)?;
            self.consume(1);
            let rhs = self.parse_assign()?;
            let span = lhs.span.union(&rhs.span);
            let kind = ExprKind::Comma { lhs: Box::new(lhs), rhs: Box::new(rhs) };
            lhs = Expr { kind, span };
        }
        self.depth = base;
        Ok(lhs)
    }

    /// `parse_assign` — assignment, right-associative (`x = y = 5`). The lvalue
    /// check on the left operand is sema's (6.5.16). Compound assignment is its
    /// own surface node carrying the underlying binary operator; sema and
    /// lowering read `x op= y` as `x = x op y` with `x` evaluated once.
    fn parse_assign(&mut self) -> Result<Expr> {
        let lhs = self.parse_cond()?;
        if self.eat(TokenKind::Punct(Punct::Eq)) {
            let rhs = self.nested("expression", Self::parse_assign)?;
            let span = lhs.span.union(&rhs.span);
            let kind = ExprKind::Assign { lhs: Box::new(lhs), rhs: Box::new(rhs) };
            return Ok(Expr { kind, span });
        }
        if let Some(op) = self
            .peek()
            .ok()
            .and_then(|tok| compound_assign_op(&tok.kind))
        {
            self.consume(1);
            let rhs = self.nested("expression", Self::parse_assign)?;
            let span = lhs.span.union(&rhs.span);
            let (lhs, rhs) = (Box::new(lhs), Box::new(rhs));
            let kind = ExprKind::CompoundAssign { op, lhs, rhs };
            return Ok(Expr { kind, span });
        }
        Ok(lhs)
    }

    /// `parse_cond` — the conditional operator (6.5.15): the middle is a full
    /// expression, the third arm recurses right-associatively (`a?b:c?d:e` is
    /// `a?b:(c?d:e)`).
    fn parse_cond(&mut self) -> Result<Expr> {
        let cond = self.parse_binary(0)?;
        if self.eat(TokenKind::Punct(Punct::Question)) {
            let then = if self.at(TokenKind::Punct(Punct::Colon)) {
                if self.extension == 0 {
                    self.warnings.push(Warning {
                        span: self.peek()?.span.clone(),
                        message: "ISO C forbids omitting the middle operand of `?:`".into(),
                        pedantic: true,
                        always: false,
                    });
                }
                None
            } else {
                Some(Box::new(self.nested("expression", Self::parse_expr)?))
            };
            self.consume_expect(TokenKind::Punct(Punct::Colon))?;
            let els = self.nested("expression", Self::parse_cond)?;
            let span = cond.span.union(&els.span);
            let kind = ExprKind::Cond { cond: Box::new(cond), then, els: Box::new(els) };
            return Ok(Expr { kind, span });
        }
        Ok(cond)
    }

    /// `parse_binary` — precedence climbing. All C binary operators parse into
    /// `Binary` nodes with their proper precedence; the unwired ones
    /// (comparisons, shifts, bitwise, logical) are rejected as TBD in sema.
    fn parse_binary(&mut self, min_bp: u8) -> Result<Expr> {
        // a left-nested fold, like the comma operator's
        let base = self.depth;
        let mut lhs = self.parse_cast_expr()?;
        while let Some((op, bp)) = self.peek().ok().and_then(|tok| bin_op(&tok.kind)) {
            if bp < min_bp {
                break;
            }
            self.deepen("expression", 1)?;
            self.consume(1);
            // left-associative: the right operand binds strictly tighter.
            let rhs = self.parse_binary(bp + 1)?;
            let span = lhs.span.union(&rhs.span);
            let kind = ExprKind::Binary { op, lhs: Box::new(lhs), rhs: Box::new(rhs) };
            lhs = Expr { kind, span };
        }
        self.depth = base;
        Ok(lhs)
    }

    /// `parse_cast_expr` — `(type) expr`, disambiguated from a parenthesised
    /// expression by peeking past the `(` for a type specifier (a keyword, or
    /// an identifier the lexer hack reads as a typedef name). The operand is
    /// itself a cast-expression (6.5.4), so `(long)(int)x` nests and
    /// `(int)x + y` binds only `x`.
    fn parse_cast_expr(&mut self) -> Result<Expr> {
        if self.at(TokenKind::Punct(Punct::LParen)) && self.type_name_ahead() {
            let lo = self.cursor;
            self.consume(1);
            let (ty, storage) = self.parse_type_name_storage(true)?;
            self.consume_expect(TokenKind::Punct(Punct::RParen))?;
            if self.at(TokenKind::Punct(Punct::LBrace)) {
                // a compound literal (6.5.2.5) is a postfix expression, so
                // subscript, member, and call operators may follow it
                let init = self.nested("initializer", Self::parse_initializer)?;
                let expr = Expr {
                    kind: ExprKind::CompoundLit(ty, storage, Box::new(init)),
                    span: self.spanned(lo),
                };
                return self.parse_postfix_tail(expr, lo);
            }
            if storage != StorageSpecs::default() {
                return Err(self.error_at(lo, "storage class specifier in a type name"));
            }
            let expr = self.nested("expression", Self::parse_cast_expr)?;
            return Ok(Expr {
                kind: ExprKind::Cast { ty, expr: Box::new(expr) },
                span: self.spanned(lo),
            });
        }
        // one level per operand: a parenthesized, prefixed, subscripted, or
        // argument expression recurses back through here
        self.nested("expression", Self::parse_unary)
    }

    /// `parse_unary` — prefix `+ - ! ~` fold into `Unary`; prefix `++`/`--`
    /// build an `IncDec`; `*`/`&` build `Deref`/`AddrOf` (their operand is a
    /// cast-expression, 6.5.4); `sizeof` accepts a parenthesized type name or
    /// a unary-expression, and `alignof`/`_Alignof` accepts a parenthesized
    /// type name or (GNU) a unary-expression (6.5.4.5).
    fn parse_unary(&mut self) -> Result<Expr> {
        let lo = self.cursor;
        // GNU `__extension__` before an expression changes nothing; the
        // operand is a cast-expression, so `__extension__ (F)(x)` is a
        // cast, not a call of the parenthesised type name.
        if self.at(TokenKind::Kw(Kw::extension)) {
            self.consume(1);
            self.extension += 1;
            let operand = self.parse_cast_expr();
            self.extension -= 1;
            return operand;
        }
        // prefix `++`/`--`: the operand is a cast-expression (6.5.4), so a
        // compound literal may carry it; the node yields the *new* value,
        // distinct from the `+ - ! ~` folds below.
        if let Some(TokenKind::Punct(p @ (Punct::PlusPlus | Punct::MinusMinus))) =
            self.peek().ok().map(|t| t.kind.clone())
        {
            self.consume(1);
            let operand = self.nested("expression", Self::parse_cast_expr)?;
            let (inc, expr) = (p == Punct::PlusPlus, Box::new(operand));
            let kind = ExprKind::IncDec { pre: true, inc, expr };
            return Ok(Expr { kind, span: self.spanned(lo) });
        }
        let op = match self.peek()?.kind.clone() {
            TokenKind::Punct(Punct::Plus) => UnOp::Plus,
            TokenKind::Punct(Punct::Minus) => UnOp::Neg,
            TokenKind::Punct(Punct::Bang) => UnOp::Not,
            TokenKind::Punct(Punct::Tilde) => UnOp::BitNot,
            TokenKind::Punct(Punct::Star) => {
                self.consume(1);
                let expr = self.parse_cast_expr()?;
                let kind = ExprKind::Deref { expr: Box::new(expr) };
                return Ok(Expr { kind, span: self.spanned(lo) });
            }
            TokenKind::Punct(Punct::Amp) => {
                self.consume(1);
                let expr = self.parse_cast_expr()?;
                let kind = ExprKind::AddrOf { expr: Box::new(expr) };
                return Ok(Expr { kind, span: self.spanned(lo) });
            }
            // GNU `__real__ x` / `__imag__ x`, unary operators like `-`
            TokenKind::Kw(kw @ (Kw::real | Kw::imag)) => {
                self.consume(1);
                let expr = self.parse_cast_expr()?;
                let kind = ExprKind::Part { imag: kw == Kw::imag, expr: Box::new(expr) };
                return Ok(Expr { kind, span: self.spanned(lo) });
            }
            TokenKind::Kw(Kw::sizeof) => {
                self.consume(1);
                if self.at(TokenKind::Punct(Punct::LParen)) && self.type_name_ahead() {
                    self.consume(1);
                    let (ty, storage) = self.parse_type_name_storage(true)?;
                    self.consume_expect(TokenKind::Punct(Punct::RParen))?;
                    if self.at(TokenKind::Punct(Punct::LBrace)) {
                        // `sizeof` of a compound literal: the operand is
                        // the literal, not the type name before it
                        let init = self.nested("initializer", Self::parse_initializer)?;
                        let expr = Expr {
                            kind: ExprKind::CompoundLit(ty, storage, Box::new(init)),
                            span: self.spanned(lo),
                        };
                        let expr = self.parse_postfix_tail(expr, lo)?;
                        let kind = ExprKind::SizeofExpr { expr: Box::new(expr) };
                        return Ok(Expr { kind, span: self.spanned(lo) });
                    }
                    if storage != StorageSpecs::default() {
                        return Err(self.error_at(lo, "storage class specifier in a type name"));
                    }
                    let kind = ExprKind::SizeofType { ty };
                    return Ok(Expr { kind, span: self.spanned(lo) });
                }
                let expr = self.nested("expression", Self::parse_unary)?;
                let kind = ExprKind::SizeofExpr { expr: Box::new(expr) };
                return Ok(Expr { kind, span: self.spanned(lo) });
            }
            TokenKind::Kw(Kw::alignof) => {
                self.consume(1);
                let is_type = self.at(TokenKind::Punct(Punct::LParen)) && self.type_name_ahead();
                self.consume_expect(TokenKind::Punct(Punct::LParen))?;
                if is_type {
                    let ty = self.parse_type_name()?;
                    self.consume_expect(TokenKind::Punct(Punct::RParen))?;
                    let kind = ExprKind::Alignof { ty };
                    return Ok(Expr { kind, span: self.spanned(lo) });
                }
                let expr = self.nested("expression", Self::parse_assign)?;
                self.consume_expect(TokenKind::Punct(Punct::RParen))?;
                let kind = ExprKind::AlignofExpr { expr: Box::new(expr) };
                return Ok(Expr { kind, span: self.spanned(lo) });
            }
            _ => return self.parse_postfix(),
        };
        self.consume(1);
        let expr = self.parse_cast_expr()?;
        let kind = ExprKind::Unary { op, expr: Box::new(expr) };
        Ok(Expr { kind, span: self.spanned(lo) })
    }

    /// `parse_postfix` — a chain of postfix operators on a primary: a
    /// function call `f(args)`, a subscript, or a postfix `++`/`--` (yielding
    /// the old value). `e1[e2]` is identical to `(*((e1)+(e2)))` (6.5.2.1p2)
    /// and is built as exactly that pair of nodes.
    fn parse_postfix(&mut self) -> Result<Expr> {
        let lo = self.cursor;
        let expr = self.parse_primary()?;
        self.parse_postfix_tail(expr, lo)
    }

    // The postfix chain after a primary, or after a compound literal whose
    // head `parse_cast_expr` built: a left-nested fold, like the comma
    // operator's.
    fn parse_postfix_tail(&mut self, mut expr: Expr, lo: usize) -> Result<Expr> {
        let base = self.depth;
        loop {
            let kind = match self.peek().ok().map(|t| t.kind.clone()) {
                Some(TokenKind::Punct(Punct::LParen)) => {
                    // `f()()` nests a call inside its callee
                    self.deepen("expression", 1)?;
                    let args = self.parse_args()?;
                    ExprKind::Call { callee: Box::new(expr), args }
                }
                Some(TokenKind::Punct(Punct::LBracket)) => {
                    self.deepen("expression", 2)?;
                    self.consume(1);
                    let index = self.parse_expr()?;
                    self.consume_expect(TokenKind::Punct(Punct::RBracket))?;
                    let sum = Expr {
                        kind: ExprKind::Binary {
                            op: BinOp::Add,
                            lhs: Box::new(expr),
                            rhs: Box::new(index),
                        },
                        span: self.spanned(lo),
                    };
                    ExprKind::Deref { expr: Box::new(sum) }
                }
                Some(TokenKind::Punct(p @ (Punct::PlusPlus | Punct::MinusMinus))) => {
                    self.deepen("expression", 1)?;
                    self.consume(1);
                    let (inc, expr) = (p == Punct::PlusPlus, Box::new(expr));
                    ExprKind::IncDec { pre: false, inc, expr }
                }
                Some(TokenKind::Punct(p @ (Punct::Dot | Punct::Arrow))) => {
                    self.deepen("expression", 1)?;
                    self.consume(1);
                    let name = self.parse_ident()?;
                    ExprKind::Member { expr: Box::new(expr), name, arrow: p == Punct::Arrow }
                }
                _ => {
                    self.depth = base;
                    return Ok(expr);
                }
            };
            expr = Expr { kind, span: self.spanned(lo) };
        }
    }

    /// A call's parenthesised argument list. Each argument is an
    /// assignment-expression, so the commas separate arguments rather than
    /// invoking the comma operator (6.5.2.2).
    fn parse_args(&mut self) -> Result<Vec<Expr>> {
        self.consume_expect(TokenKind::Punct(Punct::LParen))?;
        let mut args = Vec::new();
        if self.eat(TokenKind::Punct(Punct::RParen)) {
            return Ok(args);
        }
        loop {
            args.push(self.parse_assign()?);
            if !self.eat(TokenKind::Punct(Punct::Comma)) {
                break;
            }
        }
        self.consume_expect(TokenKind::Punct(Punct::RParen))?;
        Ok(args)
    }

    /// `parse_primary` — integer literals, identifiers, and parenthesised
    /// expressions. Every other literal kind is a later item and TBD here.
    fn parse_primary(&mut self) -> Result<Expr> {
        let lo = self.cursor;
        match self.peek()?.kind.clone() {
            TokenKind::IntConst { value, suf, decimal, overflow } => {
                let (kind, implicitly_unsigned) = int_lit(value, suf, decimal);
                self.consume(1);
                let span = self.spanned(lo);
                if overflow {
                    self.warnings.push(Warning {
                        span: span.clone(),
                        message: "integer constant is too large for its type".into(),
                        pedantic: false,
                        always: true,
                    });
                } else if implicitly_unsigned {
                    self.warnings.push(Warning {
                        span: span.clone(),
                        message: "integer constant is so large that it is unsigned".into(),
                        pedantic: false,
                        always: true,
                    });
                }
                Ok(Expr { kind, span })
            }
            TokenKind::BitIntConst { value, unsigned, overflow } => {
                self.consume(1);
                let span = self.spanned(lo);
                let ty = bitint_lit_ty(value, unsigned).filter(|_| !overflow);
                let Some(ty) = ty else {
                    return Err(span.into_error(anyhow!(
                        "`wb` constant wider than {BITINT_MAXWIDTH} bits is not yet supported (TBD)"
                    )));
                };
                Ok(Expr { kind: ExprKind::IntLit { value, ty }, span })
            }
            // parentheses don't create a node — the inner expression's own span
            // stands in for the group.
            TokenKind::Punct(Punct::LParen) => {
                if matches!(
                    self.peek2().map(|t| &t.kind),
                    Some(TokenKind::Punct(Punct::LBrace))
                ) {
                    self.consume(1);
                    let body = self.parse_comp_stmt()?;
                    self.consume_expect(TokenKind::Punct(Punct::RParen))?;
                    let StmtKind::Compound(stmts) = body.kind else {
                        unreachable!("parse_comp_stmt returns Compound");
                    };
                    return Ok(Expr { kind: ExprKind::StmtExpr { stmts }, span: self.spanned(lo) });
                }
                self.consume(1);
                let inner = self.parse_expr()?;
                self.consume_expect(TokenKind::Punct(Punct::RParen))?;
                Ok(inner)
            }
            TokenKind::Ident { value }
                if value == "__builtin_offsetof"
                    && matches!(
                        self.peek2().map(|t| &t.kind),
                        Some(TokenKind::Punct(Punct::LParen))
                    ) =>
            {
                self.consume(2);
                let ty = self.parse_type_name()?;
                self.consume_expect(TokenKind::Punct(Punct::Comma))?;
                let mut path = vec![OffsetofStep::Member(self.parse_ident()?)];
                loop {
                    if self.eat(TokenKind::Punct(Punct::Dot)) {
                        path.push(OffsetofStep::Member(self.parse_ident()?));
                    } else if self.eat(TokenKind::Punct(Punct::LBracket)) {
                        path.push(OffsetofStep::Index(self.parse_expr()?));
                        self.consume_expect(TokenKind::Punct(Punct::RBracket))?;
                    } else {
                        break;
                    }
                }
                self.consume_expect(TokenKind::Punct(Punct::RParen))?;
                Ok(Expr { kind: ExprKind::Offsetof { ty, path }, span: self.spanned(lo) })
            }
            // gcc's `__builtin_va_arg` takes a type name, so it is syntax
            // rather than a call (7.16.2.2)
            TokenKind::Ident { value } if value == "__builtin_va_arg" => {
                self.consume(1);
                self.consume_expect(TokenKind::Punct(Punct::LParen))?;
                let ap = self.parse_assign()?;
                self.consume_expect(TokenKind::Punct(Punct::Comma))?;
                let ty = self.parse_type_name()?;
                self.consume_expect(TokenKind::Punct(Punct::RParen))?;
                let kind = ExprKind::VaArg { ap: Box::new(ap), ty };
                Ok(Expr { kind, span: self.spanned(lo) })
            }
            // gcc's `__builtin_types_compatible_p` takes two type names,
            // so it is syntax rather than a call
            TokenKind::Ident { value } if value == "__builtin_convertvector" => {
                self.consume(1);
                self.consume_expect(TokenKind::Punct(Punct::LParen))?;
                let expr = self.parse_assign()?;
                self.consume_expect(TokenKind::Punct(Punct::Comma))?;
                let ty = self.parse_type_name()?;
                self.consume_expect(TokenKind::Punct(Punct::RParen))?;
                let kind = ExprKind::ConvertVector { expr: Box::new(expr), ty };
                Ok(Expr { kind, span: self.spanned(lo) })
            }
            TokenKind::Ident { value } if value == "__builtin_types_compatible_p" => {
                self.consume(1);
                self.consume_expect(TokenKind::Punct(Punct::LParen))?;
                let lhs = self.parse_type_name()?;
                self.consume_expect(TokenKind::Punct(Punct::Comma))?;
                let rhs = self.parse_type_name()?;
                self.consume_expect(TokenKind::Punct(Punct::RParen))?;
                let kind = ExprKind::TypesCompatible { lhs, rhs };
                Ok(Expr { kind, span: self.spanned(lo) })
            }
            TokenKind::Ident { value } => {
                self.consume(1);
                if value == "__builtin_classify_type"
                    && self.at(TokenKind::Punct(Punct::LParen))
                    && self.type_name_ahead()
                {
                    self.consume(1);
                    let ty = self.parse_type_name()?;
                    self.consume_expect(TokenKind::Punct(Punct::RParen))?;
                    return Ok(Expr { kind: ExprKind::ClassifyType(ty), span: self.spanned(lo) });
                }
                let kind = match self.location_builtins.get(&lo) {
                    Some(builtin) => ExprKind::LocationBuiltin(builtin.clone()),
                    None => ExprKind::Ident { name: value },
                };
                Ok(Expr { kind, span: self.spanned(lo) })
            }
            // A floating constant is `double`, or `float` with `f` (6.4.4.2p4);
            // the lexer already rounded its value to that type.
            TokenKind::FloatConst { value, suf } => {
                let ty = match suf {
                    FloatSuf::Double => CType::Double,
                    FloatSuf::Float => CType::Float,
                    FloatSuf::F32 => CType::Float32,
                    FloatSuf::F64 => CType::Float64,
                    FloatSuf::F32x => CType::Float32x,
                    FloatSuf::F128 => unreachable!("q suffixes lex as Float128Const"),
                    FloatSuf::F16 => unreachable!("f16 suffixes lex as Float16Const"),
                };
                self.consume(1);
                Ok(Expr { kind: ExprKind::FloatLit { value, ty }, span: self.spanned(lo) })
            }
            TokenKind::Float128Const { bits } => {
                self.consume(1);
                Ok(Expr { kind: ExprKind::Float128Lit { bits }, span: self.spanned(lo) })
            }
            TokenKind::Float16Const { bits } => {
                self.consume(1);
                Ok(Expr { kind: ExprKind::Float16Lit { bits }, span: self.spanned(lo) })
            }
            // GNU imaginary constant: its real value times `i`
            TokenKind::ImaginaryConst { real } => {
                let mut implicitly_unsigned = false;
                let mut overflow = false;
                let real = match *real {
                    TokenKind::IntConst { value, suf, decimal, overflow: ov } => {
                        let (kind, warn) = int_lit(value, suf, decimal);
                        implicitly_unsigned = warn;
                        overflow = ov;
                        kind
                    }
                    TokenKind::FloatConst { value, suf } => {
                        let ty = match suf {
                            FloatSuf::Double => CType::Double,
                            FloatSuf::Float => CType::Float,
                            FloatSuf::F32 => CType::Float32,
                            FloatSuf::F64 => CType::Float64,
                            FloatSuf::F32x => CType::Float32x,
                            FloatSuf::F128 => unreachable!("q suffixes lex as Float128Const"),
                            FloatSuf::F16 => unreachable!("f16 suffixes lex as Float16Const"),
                        };
                        ExprKind::FloatLit { value, ty }
                    }
                    TokenKind::LongDoubleConst { value, f64x } => ExprKind::LongDoubleLit {
                        value,
                        ty: if f64x {
                            CType::Float64x
                        } else {
                            CType::LongDouble
                        },
                    },
                    TokenKind::Float128Const { bits } => ExprKind::Float128Lit { bits },
                    TokenKind::Float16Const { bits } => ExprKind::Float16Lit { bits },
                    _ => unreachable!("unexpected token inside ImaginaryConst"),
                };
                self.consume(1);
                let span = self.spanned(lo);
                if overflow {
                    self.warnings.push(Warning {
                        span: span.clone(),
                        message: "integer constant is too large for its type".into(),
                        pedantic: false,
                        always: true,
                    });
                } else if implicitly_unsigned {
                    self.warnings.push(Warning {
                        span: span.clone(),
                        message: "integer constant is so large that it is unsigned".into(),
                        pedantic: false,
                        always: true,
                    });
                }
                let real = Box::new(Expr { kind: real, span: span.clone() });
                let extension = self.extension > 0;
                Ok(Expr { kind: ExprKind::Imaginary { real, extension }, span })
            }
            // `long double` with `l`/`L`, rounded by the lexer to `f80`
            // (`f64x` spells `_Float64x` at the same representation)
            TokenKind::LongDoubleConst { value, f64x } => {
                self.consume(1);
                Ok(Expr {
                    kind: ExprKind::LongDoubleLit {
                        value,
                        ty: if f64x {
                            CType::Float64x
                        } else {
                            CType::LongDouble
                        },
                    },
                    span: self.spanned(lo),
                })
            }
            // A character constant's type is `int` (plain), `wchar_t`/`int` (`L`),
            // `char8_t`/`unsigned char` (`u8`, C23), `char16_t`/`unsigned short` (`u`),
            // or `char32_t`/`unsigned int` (`U`) (6.4.4.4).
            TokenKind::CharConst { value, enc } => {
                let (value, ty) = match enc {
                    CharEnc::Plain | CharEnc::Wide => (value as i64 as u64, IntTy::Int),
                    CharEnc::Utf8 => (u64::from(value as u8), IntTy::UChar),
                    CharEnc::Utf16 => (u64::from(value as u16), IntTy::UShort),
                    CharEnc::Utf32 => (u64::from(value as u32), IntTy::UInt),
                };
                self.consume(1);
                let value = u128::from(value);
                Ok(Expr { kind: ExprKind::IntLit { value, ty }, span: self.spanned(lo) })
            }
            // phase 6 already joined adjacent literals into this one token
            TokenKind::StrLit { value, enc } => {
                self.consume(1);
                Ok(Expr { kind: ExprKind::StrLit { value, enc }, span: self.spanned(lo) })
            }
            // `true`/`false` are constants of type `bool`, values 1/0 (6.4.4.6).
            TokenKind::Kw(kw @ (Kw::_true | Kw::_false)) => {
                self.consume(1);
                Ok(Expr {
                    kind: ExprKind::IntLit { value: (kw == Kw::_true) as u128, ty: IntTy::Bool },
                    span: self.spanned(lo),
                })
            }
            // `nullptr` is the predefined constant of type `nullptr_t` (6.4.4.6).
            TokenKind::Kw(Kw::nullptr) => {
                self.consume(1);
                Ok(Expr { kind: ExprKind::Nullptr, span: self.spanned(lo) })
            }
            TokenKind::Kw(Kw::_Generic) => self.parse_generic(lo),
            // GNU's unary `&&` takes a label's address
            TokenKind::Punct(Punct::AmpAmp)
                if matches!(self.peek2().map(|t| &t.kind), Some(TokenKind::Ident { .. })) =>
            {
                self.consume(1);
                let name = self.parse_ident()?;
                let id = self.next_label;
                self.next_label += 1;
                Ok(Expr { kind: ExprKind::LabelAddr { name, id }, span: self.spanned(lo) })
            }
            _ => {
                self.reject_tbd_syntax()?;
                Err(self.error("expected an expression"))
            }
        }
    }
    /// `parse_generic` — `_Generic ( controlling-operand , generic-assoc-list )`
    /// (6.5.1.1; C23/GCC extension also allows a type-name controlling operand).
    fn parse_generic(&mut self, lo: usize) -> Result<Expr> {
        self.consume(1); // `_Generic`
        self.consume_expect(TokenKind::Punct(Punct::LParen))?;
        let ctrl_lo = self.cursor;
        let is_type = match self.peek().map(|t| &t.kind) {
            Ok(TokenKind::Kw(Kw::attribute)) => true,
            Ok(kind) => self.is_type_start(kind),
            Err(_) => false,
        };
        let ctrl = if is_type {
            GenericCtrl::Type(self.parse_type_name()?)
        } else {
            GenericCtrl::Expr(Box::new(self.nested("expression", Self::parse_assign)?))
        };
        let ctrl_span = self.spanned(ctrl_lo);
        self.consume_expect(TokenKind::Punct(Punct::Comma))?;

        let mut assocs = Vec::new();
        loop {
            let assoc_lo = self.cursor;
            let ty = if self.eat(TokenKind::Kw(Kw::default)) {
                None
            } else {
                Some(self.parse_type_name()?)
            };
            self.consume_expect(TokenKind::Punct(Punct::Colon))?;
            let expr = self.nested("expression", Self::parse_assign)?;
            assocs.push(GenericAssoc { ty, expr, span: self.spanned(assoc_lo) });
            if !self.eat(TokenKind::Punct(Punct::Comma)) {
                break;
            }
        }
        self.consume_expect(TokenKind::Punct(Punct::RParen))?;
        let kind = ExprKind::Generic { ctrl, ctrl_span, assocs };
        Ok(Expr { kind, span: self.spanned(lo) })
    }
}

/// The binary operator and its left-binding power (FE-19, lowest→highest all
/// left-associative), or `None` if the token is not a binary operator.
fn bin_op(kind: &TokenKind) -> Option<(BinOp, u8)> {
    let TokenKind::Punct(p) = kind else {
        return None;
    };
    let pair = match p {
        Punct::PipePipe => (BinOp::LogOr, 1),
        Punct::AmpAmp => (BinOp::LogAnd, 2),
        Punct::Pipe => (BinOp::BitOr, 3),
        Punct::Caret => (BinOp::BitXor, 4),
        Punct::Amp => (BinOp::BitAnd, 5),
        Punct::EqEq => (BinOp::Eq, 6),
        Punct::BangEq => (BinOp::Ne, 6),
        Punct::Lt => (BinOp::Lt, 7),
        Punct::Gt => (BinOp::Gt, 7),
        Punct::LtEq => (BinOp::Le, 7),
        Punct::GtEq => (BinOp::Ge, 7),
        Punct::LtLt => (BinOp::Shl, 8),
        Punct::GtGt => (BinOp::Shr, 8),
        Punct::Plus => (BinOp::Add, 9),
        Punct::Minus => (BinOp::Sub, 9),
        Punct::Star => (BinOp::Mul, 10),
        Punct::Slash => (BinOp::Div, 10),
        Punct::Percent => (BinOp::Rem, 10),
        _ => return None,
    };
    Some(pair)
}

/// The underlying binary operator of a compound-assignment punctuator
/// (`+=` → `Add`, `<<=` → `Shl`, ...), or `None` for any other token. Simple
/// `=` is not a compound assignment and is matched separately.
fn compound_assign_op(kind: &TokenKind) -> Option<BinOp> {
    let TokenKind::Punct(p) = kind else {
        return None;
    };
    Some(match p {
        Punct::PlusEq => BinOp::Add,
        Punct::MinusEq => BinOp::Sub,
        Punct::StarEq => BinOp::Mul,
        Punct::SlashEq => BinOp::Div,
        Punct::PercentEq => BinOp::Rem,
        Punct::LtLtEq => BinOp::Shl,
        Punct::GtGtEq => BinOp::Shr,
        Punct::AmpEq => BinOp::BitAnd,
        Punct::CaretEq => BinOp::BitXor,
        Punct::PipeEq => BinOp::BitOr,
        _ => return None,
    })
}

/// The `__attr__` spelling of an attribute name is the same attribute as
/// `attr` (6.7.13.1p3 for `[[...]]`, and gcc's spelling inside
/// `__attribute__((...))`).
fn normalize_attr_name(name: String) -> String {
    match name.strip_prefix("__").and_then(|n| n.strip_suffix("__")) {
        Some(inner) if !inner.is_empty() => inner.to_owned(),
        _ => name,
    }
}

/// The argument-clause constraints gcc enforces as errors (6.7.13.3): an
/// empty clause must be omitted, the no-argument standard attributes take
/// none, and `deprecated`/`nodiscard` take at most one string literal.
/// Unknown and vendor-scoped attributes take any balanced clause.
fn check_attr_args(attr: &Attr) -> Result<()> {
    let err = |msg: String| attr.span.clone().into_error(anyhow!("{msg}"));
    if attr.style == AttrStyle::C23 && matches!(attr.args, AttrArgs::Empty) {
        return Err(err(
            "parentheses must be omitted if attribute argument list is empty".into(),
        ));
    }
    if let Some(name) = attr.standard_name() {
        return match (name, &attr.args) {
            ("deprecated" | "nodiscard", AttrArgs::None | AttrArgs::StringLit(_)) => Ok(()),
            ("deprecated" | "nodiscard", _) => Err(err(format!(
                "expected string literal in `{name}` attribute"
            ))),
            (_, AttrArgs::None) => Ok(()),
            (_, _) => Err(err(format!(
                "`{name}` attribute does not take any arguments"
            ))),
        };
    }
    if attr.style == AttrStyle::Gnu
        && attr.name == "deprecated"
        && !matches!(attr.args, AttrArgs::None | AttrArgs::StringLit(_))
    {
        return Err(err("deprecated message is not a string".into()));
    }
    Ok(())
}

/// A keyword that begins a type specifier (used to detect declarations and to
/// disambiguate casts). The FE-13 fold will consume these; here they only gate
/// diagnostics.
/// The IEC 60559 type an identifier spells (`_Float32` and friends),
/// recognised contextually in the specifier loop: these spellings are
/// not lexer keywords, so glibc's typedefs of them (kept for the
/// claimed old GCC) still parse as declarator names, while uses as a
/// type specifier resolve to the IEC types.
fn floatn_base(name: &str) -> Option<CType> {
    Some(match name {
        "_Float32" => CType::Float32,
        "_Float64" => CType::Float64,
        "_Float32x" => CType::Float32x,
        "_Float64x" => CType::Float64x,
        "_Float128" | "__float128" => CType::Float128,
        "_Float16" => CType::Float16,
        _ => return None,
    })
}

fn is_type_kw(kw: &Kw) -> bool {
    matches!(
        kw,
        Kw::void
            | Kw::bool
            | Kw::char
            | Kw::short
            | Kw::int
            | Kw::int128
            | Kw::long
            | Kw::signed
            | Kw::unsigned
            | Kw::float
            | Kw::double
            | Kw::_const
            | Kw::volatile
            | Kw::restrict
            | Kw::_struct
            | Kw::union
            | Kw::_enum
            | Kw::_BitInt
            | Kw::_Complex
            | Kw::_Atomic
            | Kw::alignas
            | Kw::_typeof
            | Kw::typeof_unqual
            | Kw::auto
            | Kw::gnu_auto
            | Kw::register
            | Kw::_static
            | Kw::_extern
            | Kw::thread_local
            | Kw::typedef
            | Kw::constexpr
            | Kw::inline
            | Kw::_Noreturn
    )
}

/// Fold a specifier run's qualifiers into its base: onto the spelled-out
/// type directly, or beside a typedef name for sema to apply to the type
/// the name denotes.
fn qualified_base(quals: Quals, base: ParsedBase) -> ParsedBase {
    match base {
        ParsedBase::Typedef(name, _) => ParsedBase::Typedef(name, quals),
        ParsedBase::Type(ty) => ParsedBase::Type(CType::qualified(quals, ty)),
        ParsedBase::Record { spec, .. } => ParsedBase::Record { quals, spec },
        ParsedBase::Enum { spec, .. } => ParsedBase::Enum { quals, spec },
        ParsedBase::Typeof { spec, .. } => ParsedBase::Typeof { quals, spec },
        ParsedBase::BitInt { spec, .. } => ParsedBase::BitInt { quals, spec },
        ParsedBase::AtomicSpec { spec, .. } => ParsedBase::AtomicSpec { quals, spec },
        ParsedBase::AtomicQual { base, .. } => ParsedBase::AtomicQual { quals, base },
        ParsedBase::Auto(_) => ParsedBase::Auto(quals),
        ParsedBase::GnuAuto { atomic, .. } => ParsedBase::GnuAuto { quals, atomic },
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DeclContext {
    File,
    Block,
    ForInit,
}

/// A declaration's specifiers and first declarator, or a declaration of a
/// struct/union tag alone (N3220 6.7.1).
enum DeclHead {
    Tag(Rc<RecordSpec>, Vec<Attr>),
    EnumTag(Rc<EnumSpec>, Vec<Attr>),
    Item(DeclItem),
}

// The storage class, function specifiers, base type, specifier attributes,
// alignment specifiers, the declarator's first token, its name, its
// derivations, and the attributes after it.
type DeclItem = (
    StorageSpecs,
    FuncSpecs,
    ParsedBase,
    Vec<Attr>,
    Vec<AlignSpec>,
    usize,
    String,
    Vec<Derived>,
    Vec<Attr>,
);

/// Whether a declarator names what it declares: always in a declaration,
/// optionally in a parameter, never in a type name (6.7.7).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Naming {
    Required,
    Optional,
    Abstract,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{diagnostic::SourceManager, lexer::Lexer, sema::Sema, types::LangMode};

    fn parse(source: &str) -> Result<TranslationUnit> {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT_FILE: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "chellsey-parser-{}-{}.c",
            std::process::id(),
            NEXT_FILE.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::write(&path, source).unwrap();
        let sources = SourceManager::new();
        let tokens = Lexer::new(&sources, LangMode::default())
            .lex(&path)
            .unwrap();
        std::fs::remove_file(path).unwrap();
        Parser::new(tokens).parse()
    }

    #[test]
    fn diagnostics_at_eof_use_the_source_end() {
        for source in [
            "",
            "/* comment */",
            "#if 0\nint x;\n#endif\n",
            "int main(void) { return 1 +\n",
            "int main(void) {\n",
        ] {
            let error = parse(source).unwrap_err();
            assert_eq!(
                (error.span.start, error.span.end),
                (source.len(), source.len())
            );
        }
        assert_eq!(
            parse("int main(void) {").unwrap_err().to_string(),
            "expected '}'"
        );
    }

    #[test]
    fn local_errors_cover_only_the_offending_declarator() {
        for (source, declarator) in [
            ("int main(void) { int a = 1, a = 2; }", "a = 2"),
            ("int main(void) { int a = 1, b[]; }", "b[]"),
            ("int main(void) { void *a, b; }", "b"),
            ("int f(void), g(void)[3];", "g(void)[3]"),
            ("int f(void), f;", "f"),
        ] {
            let unit = parse(source).unwrap();
            let error = Sema::new(LangMode::default()).analyze(unit).unwrap_err();
            let start = source.rfind(declarator).unwrap();
            assert_eq!(
                (error.span.start, error.span.end),
                (start, start + declarator.len() - 1)
            );
        }
    }
}
