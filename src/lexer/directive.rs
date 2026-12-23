use std::{cell::Cell, rc::Rc};

use anyhow::Result;

use super::{HideSet, PPKind, PPToken, Punct, VA_ARGS, VA_OPT, dfa};
use crate::diagnostic::Span;
use crate::types::{FxHashMap, LangMode, Std};

const DEFINED: &str = "defined";
const MAX_MACRO_DEPTH: usize = 256;
// N3220 6.10.9: the pragma operator. Like gcc, it tests as defined and may not
// be `#define`d or `#undef`ed.
const PRAGMA_OP: &str = "_Pragma";

// N3220 6.10.2: conditional inclusion feature-test operators. They test as
// defined under `defined`/`#ifdef` and may not be `#define`d or `#undef`ed.
const COND_OPS: &[&str] = &[
    "__has_include",
    "__has_include_next",
    "__has_embed",
    "__has_c_attribute",
    "__has_attribute",
    "__has_builtin",
];

const HAS_ATTRIBUTE: &str = "__has_attribute";
const HAS_C_ATTRIBUTE: &str = "__has_c_attribute";
const HAS_BUILTIN: &str = "__has_builtin";

// The value of a `__has_builtin` clause over its (already macro-expanded)
// operand tokens: 1 exactly when sema implements the named builtin
// (`crate::sema::is_known_builtin`), else 0.
pub(crate) fn has_builtin_value(op: &PPToken, inner: &[PPToken], mode: LangMode) -> Result<i64> {
    let [name] = inner else {
        return Err(match inner.split_first() {
            Some((first, _)) if first.kind == PPKind::Ident => first.err(format!(
                "expected `)` after `{}` in `__has_builtin`",
                first.text
            )),
            _ => op.err("macro `__has_builtin` requires an identifier"),
        }
        .into());
    };
    if name.kind != PPKind::Ident {
        return Err(name
            .err("macro `__has_builtin` requires an identifier")
            .into());
    }
    Ok(crate::sema::is_known_builtin(&name.text, mode) as i64)
}

// The value of a `__has_attribute` / `__has_c_attribute` clause over its
// (already macro-expanded) operand tokens: gcc's 202311 for a supported C
// standard attribute unscoped, 1 for a supported GNU attribute (in
// `__has_attribute`, or scoped `gnu::` in either), and 0 otherwise. The
// GNU list is sema's (`crate::sema::is_known_gnu_attribute`), the one
// place new attributes are added.
pub(crate) fn has_attribute_value(op: &PPToken, inner: &[PPToken]) -> Result<i64> {
    // attribute-token is `ident` or `ident :: ident`
    let valid = match inner {
        [a] => a.kind == PPKind::Ident,
        [a, sep, b] => {
            a.kind == PPKind::Ident && sep.is_punct(Punct::ColonColon) && b.kind == PPKind::Ident
        }
        _ => false,
    };
    if !valid {
        return Err(inner
            .first()
            .unwrap_or(op)
            .err(format!("expected attribute token in `{}`", op.text))
            .into());
    }
    fn normalize(name: &str) -> &str {
        match name.strip_prefix("__").and_then(|n| n.strip_suffix("__")) {
            Some(inner) if !inner.is_empty() => inner,
            _ => name,
        }
    }
    let value = match inner {
        [name] => {
            let name = normalize(&name.text);
            if crate::ast::is_standard_attr(name) {
                202311
            } else if op.text == HAS_ATTRIBUTE && crate::sema::is_known_gnu_attribute(name) {
                1
            } else {
                0
            }
        }
        [scope, _, name] => {
            let scope_ok = matches!(scope.text.as_str(), "gnu" | "__gnu__");
            if scope_ok && crate::sema::is_known_gnu_attribute(normalize(&name.text)) {
                1
            } else {
                0
            }
        }
        _ => unreachable!(),
    };
    Ok(value)
}

pub(crate) fn is_cond_op(name: &str) -> bool {
    COND_OPS.contains(&name)
}

/// Whether `name` is considered defined by `defined`, `#ifdef`, `#ifndef`,
/// `#elifdef`, or `#elifndef` (N3220 6.10.2).
pub fn is_defined(macros: &Macros, name: &str) -> bool {
    macros.contains_key(name) || is_cond_op(name) || name == PRAGMA_OP
}

/// The macro table, keyed by macro name. Threaded through preprocessing so
/// definitions from an included file apply to its includer.
pub type Macros = FxHashMap<String, MacroDef>;

/// Presumed line and file provider for `__LINE__` and `__FILE__` expansion
/// (N3220 6.10.10.2).
pub trait ExpansionLoc {
    fn line(&self, span: &Span) -> u64;
    fn file(&self) -> &str;
    fn mode(&self) -> LangMode {
        LangMode::default()
    }
}

/// Result of requesting the next continuation text line during macro expansion.
pub enum MoreTokens<'a> {
    Tokens(&'a [PPToken]),
    Directive,
    End,
}

/// Supplies following text lines when a function-like macro invocation crosses
/// line boundaries (N3220 6.10.5p11). A closed token list (directive operand or
/// prescanned argument) always returns `MoreTokens::End`.
pub trait TokenSource {
    fn next_tokens(&mut self) -> MoreTokens<'_>;

    // Consume the directive line `next_tokens` just reported, as the
    // tokens after its `#` plus its end offset, for a directive met
    // inside a `_Pragma` operand (gcc executes it and continues).
    fn take_directive(&mut self) -> Option<(Vec<PPToken>, usize)> {
        None
    }
}

struct ClosedSource;

impl TokenSource for ClosedSource {
    fn next_tokens(&mut self) -> MoreTokens<'_> {
        MoreTokens::End
    }
}

/// Validated macro definition (N3220 6.10.5) or immutable predefined macro
/// (6.10.10.1). Structural constraints (no leading, trailing, or consecutive
/// `##`, 6.10.5.3p1; no nested `__VA_OPT__`, 6.10.5.1p3) are unrepresentable in
/// the body types; parameter uniqueness, `#` targets, and `ParamIdx` bounds are
/// enforced by construction. Expansion can still fail on invocation-time
/// constraints (arity mismatch, unterminated argument list, invalid paste or
/// stringize result).
#[derive(Debug, Clone)]
pub struct MacroDef(MacroBody);

#[derive(Debug, Clone)]
enum MacroBody {
    User { kind: UserKind, identity: Vec<IdentityToken> },
    Predefined(Predefined),
}

#[derive(Debug, Clone)]
enum Predefined {
    Fixed { kind: PPKind, text: String },
    Line,
    File,
    Counter(Rc<Cell<u64>>),
}

/// Canonical token for 6.10.5p2 redefinition equivalence: spelling, kind, and
/// white-space separation (normalized to `false` on token 0).
#[derive(Debug, Clone, PartialEq, Eq)]
struct IdentityToken {
    kind: PPKind,
    text: String,
    ws: bool,
}

#[derive(Debug, Clone)]
enum UserKind {
    Object(Vec<Item<PPToken>>),
    Function(FuncKind),
}

#[derive(Debug, Clone)]
enum FuncKind {
    Fixed {
        params: Vec<String>,
        body: Vec<Item<BaseAtom<ParamIdx>>>,
    },
    Variadic {
        fixed_params: Vec<String>,
        // The GNU named variadic parameter (`args...`), if spelled; in
        // that case `__VA_ARGS__` stays a literal identifier in the body.
        va_name: Option<String>,
        body: Vec<Item<VarAtom>>,
    },
}

/// Validated index into a function-like macro's fixed parameter list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ParamIdx(usize);

/// Parameter reference valid inside a variadic macro (and inside `__VA_OPT__`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VaParam {
    Fixed(ParamIdx),
    VaArgs,
    Named,
}

/// One replacement-list unit, owning the white-space separation before it in
/// its enclosing sequence (always `false` on index 0, so replacement lists and
/// `__VA_OPT__` bodies never carry definition-site leading white space).
#[derive(Debug, Clone)]
struct Item<A> {
    ws: bool,
    kind: ItemKind<A>,
}

/// Standalone atom or `##` paste chain of at least two atoms. Leading,
/// trailing, and consecutive `##` (6.10.5.3p1) are unrepresentable.
#[derive(Debug, Clone)]
enum ItemKind<A> {
    Single(A),
    Paste(PasteChain<A>),
}

/// Two or more atoms joined by `##`, carrying each operator's span.
#[derive(Debug, Clone)]
struct PasteChain<A> {
    first: A,
    second: (Span, A),
    rest: Vec<(Span, A)>,
}

/// Function-like replacement atom without `__VA_OPT__`, parameterized by the
/// legal parameter reference type (`ParamIdx` in fixed macros, `VaParam` in
/// variadic macros and `__VA_OPT__` bodies). Literal tokens have `ws = false`;
/// enclosing `Item.ws` is the single owner of leading white space.
#[derive(Debug, Clone)]
enum BaseAtom<P> {
    Literal(PPToken),
    Param(P),
    Stringize { param: P, span: Span },
}

/// Top-level atom of a variadic function-like macro. `__VA_OPT__` holds
/// `Item<BaseAtom<VaParam>>`, making nested `__VA_OPT__` (6.10.5.1p3)
/// unrepresentable.
#[derive(Debug, Clone)]
enum VarAtom {
    Base(BaseAtom<VaParam>),
    VaOpt(Vec<Item<BaseAtom<VaParam>>>),
    StringizeVaOpt { body: Vec<Item<BaseAtom<VaParam>>>, span: Span },
}

/// Zero-index slice cursor for parsing directive lines without raw indexing.
struct Cursor<'a> {
    tokens: &'a [PPToken],
}

impl<'a> Cursor<'a> {
    fn new(tokens: &'a [PPToken]) -> Self {
        Self { tokens }
    }

    fn peek(&self) -> Option<&'a PPToken> {
        self.tokens.first()
    }

    fn next(&mut self) -> Option<&'a PPToken> {
        let (first, rest) = self.tokens.split_first()?;
        self.tokens = rest;
        Some(first)
    }

    fn next_if(&mut self, pred: impl FnOnce(&PPToken) -> bool) -> Option<&'a PPToken> {
        let first = self.tokens.first()?;
        if pred(first) { self.next() } else { None }
    }

    fn rest(&self) -> &'a [PPToken] {
        self.tokens
    }

    /// Consume balanced tokens up to the matching `)` for an already-consumed
    /// `lparen`, returning the inner slice.
    fn take_balanced(&mut self, lparen: &PPToken, err_msg: &str) -> Result<&'a [PPToken]> {
        let mut depth: usize = 1;
        for (idx, tok) in self.tokens.iter().enumerate() {
            if tok.is_punct(Punct::LParen) {
                depth += 1;
            } else if tok.is_punct(Punct::RParen) {
                depth -= 1;
                if depth == 0 {
                    let (inner, after) = self.tokens.split_at(idx);
                    self.tokens = after.split_first().map_or(&[], |(_, tail)| tail);
                    return Ok(inner);
                }
            }
        }
        Err(lparen.err(err_msg).into())
    }
}

fn strip_ws(tok: &PPToken) -> PPToken {
    let mut t = tok.clone();
    t.ws = false;
    t
}

fn dump_base<P>(atom: &BaseAtom<P>, render: &dyn Fn(&P) -> String) -> String {
    match atom {
        BaseAtom::Literal(tok) => tok.text.clone(),
        BaseAtom::Param(p) => render(p),
        BaseAtom::Stringize { param, .. } => format!("#{}", render(param)),
    }
}

fn dump_items(items: &[Item<PPToken>], _params: &[String]) -> String {
    let mut out = String::new();
    for (i, item) in items.iter().enumerate() {
        if item.ws && i > 0 {
            out.push(' ');
        }
        match &item.kind {
            ItemKind::Single(tok) => out.push_str(&tok.text),
            ItemKind::Paste(chain) => {
                out.push_str(&chain.first.text);
                out.push_str(" ## ");
                out.push_str(&chain.second.1.text);
                for (_, atom) in &chain.rest {
                    out.push_str(" ## ");
                    out.push_str(&atom.text);
                }
            }
        }
    }
    if items.is_empty() {
        String::new()
    } else {
        format!(" {out}")
    }
}

fn dump_fixed_items(items: &[Item<BaseAtom<ParamIdx>>], params: &[String]) -> String {
    let render = |p: &ParamIdx| params.get(p.0).cloned().unwrap_or_default();
    let mut out = String::new();
    for (i, item) in items.iter().enumerate() {
        if item.ws && i > 0 {
            out.push(' ');
        }
        match &item.kind {
            ItemKind::Single(atom) => out.push_str(&dump_base(atom, &render)),
            ItemKind::Paste(chain) => {
                out.push_str(&dump_base(&chain.first, &render));
                out.push_str(" ## ");
                out.push_str(&dump_base(&chain.second.1, &render));
                for (_, atom) in &chain.rest {
                    out.push_str(" ## ");
                    out.push_str(&dump_base(atom, &render));
                }
            }
        }
    }
    if items.is_empty() {
        String::new()
    } else {
        format!(" {out}")
    }
}

fn dump_var_items(items: &[Item<VarAtom>], params: &[String], va_name: Option<&str>) -> String {
    let render = |p: &VaParam| match p {
        VaParam::Fixed(i) => params.get(i.0).cloned().unwrap_or_default(),
        VaParam::VaArgs => "__VA_ARGS__".to_owned(),
        VaParam::Named => va_name.unwrap_or_default().to_owned(),
    };
    let base = |items: &[Item<BaseAtom<VaParam>>]| {
        let mut out = String::new();
        for (i, item) in items.iter().enumerate() {
            if item.ws && i > 0 {
                out.push(' ');
            }
            match &item.kind {
                ItemKind::Single(atom) => out.push_str(&dump_base(atom, &render)),
                ItemKind::Paste(chain) => {
                    out.push_str(&dump_base(&chain.first, &render));
                    out.push_str(" ## ");
                    out.push_str(&dump_base(&chain.second.1, &render));
                    for (_, atom) in &chain.rest {
                        out.push_str(" ## ");
                        out.push_str(&dump_base(atom, &render));
                    }
                }
            }
        }
        out
    };
    let mut out = String::new();
    for (i, item) in items.iter().enumerate() {
        if item.ws && i > 0 {
            out.push(' ');
        }
        match &item.kind {
            ItemKind::Single(VarAtom::Base(atom)) => out.push_str(&dump_base(atom, &render)),
            ItemKind::Single(VarAtom::VaOpt(inner)) => {
                out.push_str(&format!("__VA_OPT__({})", base(inner)))
            }
            ItemKind::Single(VarAtom::StringizeVaOpt { body, .. }) => {
                out.push_str(&format!("#__VA_OPT__({})", base(body)))
            }
            ItemKind::Paste(chain) => {
                let render_atom = |a: &VarAtom| match a {
                    VarAtom::Base(b) => dump_base(b, &render),
                    VarAtom::VaOpt(inner) => format!("__VA_OPT__({})", base(inner)),
                    VarAtom::StringizeVaOpt { body, .. } => format!("#__VA_OPT__({})", base(body)),
                };
                out.push_str(&render_atom(&chain.first));
                out.push_str(" ## ");
                out.push_str(&render_atom(&chain.second.1));
                for (_, atom) in &chain.rest {
                    out.push_str(" ## ");
                    out.push_str(&render_atom(atom));
                }
            }
        }
    }
    if items.is_empty() {
        String::new()
    } else {
        format!(" {out}")
    }
}

/// Parse and validate the macro identifier for `#define` or `#undef`.
fn parse_macro_name<'a>(cur: &mut Cursor<'a>, dir_tok: &PPToken) -> Result<&'a PPToken> {
    let Some(name_tok) = cur.next() else {
        return Err(dir_tok
            .err(format!("expected macro name after `#{}`", dir_tok.text))
            .into());
    };
    if name_tok.kind != PPKind::Ident {
        return Err(name_tok.err("macro name must be an identifier").into());
    }
    // 6.10.9p2 / 6.10.2: `defined` and the conditional feature-test operators
    // shall not be the subject of `#define` or `#undef`; nor shall `_Pragma`.
    if name_tok.text == DEFINED || name_tok.text == PRAGMA_OP || is_cond_op(&name_tok.text) {
        return Err(name_tok
            .err(format!(
                "`{}` cannot be used as a macro name",
                name_tok.text
            ))
            .into());
    }
    // 6.10.5p5: `__VA_ARGS__` and `__VA_OPT__` may only occur in variadic replacement lists.
    if name_tok.text == VA_ARGS || name_tok.text == VA_OPT {
        return Err(name_tok
            .err(format!(
                "`{}` cannot be used as a macro name",
                name_tok.text
            ))
            .into());
    }
    Ok(name_tok)
}

/// Process a `#define` line: `directive` is the `define` token, `operands`
/// the rest of the line.
pub fn define(macros: &mut Macros, directive: &PPToken, operands: &[PPToken]) -> Result<bool> {
    let mut cur = Cursor::new(operands);
    let name_tok = parse_macro_name(&mut cur, directive)?;
    // 6.10.10.1p4: predefined macro names shall not be defined or undefined.
    if macros
        .get(&name_tok.text)
        .is_some_and(MacroDef::is_predefined)
    {
        return Err(name_tok
            .err("predefined macro cannot be defined or undefined")
            .into());
    }

    let def = MacroDef::parse(cur.rest())?;
    // gcc lets `__COUNTER__` be redefined (with a warning we do not emit)
    if macros.get(&name_tok.text).is_some_and(MacroDef::is_counter) {
        macros.insert(name_tok.text.clone(), def);
        return Ok(false);
    }
    // A non-identical redefinition replaces the previous definition and
    // reports `true` so the caller can warn, as gcc does ("X" redefined,
    // an error only under -pedantic-errors). An identical redefinition
    // (6.10.5p2: same token sequence and spelling, whitespace included)
    // is silently accepted.
    let redefined = match macros.get(&name_tok.text) {
        Some(prev) => !prev.is_identical_to(&def),
        None => false,
    };
    macros.insert(name_tok.text.clone(), def);
    Ok(redefined)
}

/// Process a `#undef` line: `directive` is the `undef` token, `operands`
/// the rest of the line.
pub fn undef(macros: &mut Macros, directive: &PPToken, operands: &[PPToken]) -> Result<()> {
    let mut cur = Cursor::new(operands);
    let name_tok = parse_macro_name(&mut cur, directive)?;
    if macros
        .get(&name_tok.text)
        .is_some_and(MacroDef::is_predefined)
    {
        return Err(name_tok
            .err("predefined macro cannot be defined or undefined")
            .into());
    }
    if let Some(extra) = cur.next() {
        return Err(extra.err("extra tokens after `#undef`").into());
    }
    macros.remove(&name_tok.text);
    Ok(())
}

impl MacroDef {
    pub fn predefined_token(kind: PPKind, text: String) -> Self {
        Self(MacroBody::Predefined(Predefined::Fixed { kind, text }))
    }

    pub fn predefined_line() -> Self {
        Self(MacroBody::Predefined(Predefined::Line))
    }

    pub fn predefined_file() -> Self {
        Self(MacroBody::Predefined(Predefined::File))
    }

    pub fn predefined_counter() -> Self {
        Self(MacroBody::Predefined(Predefined::Counter(Rc::new(
            Cell::new(0),
        ))))
    }

    pub fn is_predefined(&self) -> bool {
        matches!(
            &self.0,
            MacroBody::Predefined(Predefined::Fixed { .. } | Predefined::Line | Predefined::File)
        )
    }

    fn is_counter(&self) -> bool {
        matches!(self.0, MacroBody::Predefined(Predefined::Counter(_)))
    }

    /// The definition in gcc `-dM` spelling (`#define NAME body`), or
    /// `None` for the dynamic predefined macros (`__LINE__`, `__FILE__`)
    /// that gcc does not dump.
    pub fn dump_definition(&self, name: &str) -> Option<String> {
        match &self.0 {
            MacroBody::Predefined(Predefined::Fixed { text, .. }) => Some(if text.is_empty() {
                format!("#define {name}\n")
            } else {
                format!("#define {name} {text}\n")
            }),
            MacroBody::Predefined(Predefined::Line | Predefined::File | Predefined::Counter(_)) => {
                None
            }
            MacroBody::User { kind: UserKind::Object(items), .. } => {
                Some(format!("#define {name}{}\n", dump_items(items, &[])))
            }
            MacroBody::User {
                kind: UserKind::Function(FuncKind::Fixed { params, body }), ..
            } => Some(format!(
                "#define {name}({}){}\n",
                params.join(","),
                dump_fixed_items(body, params)
            )),
            MacroBody::User {
                kind: UserKind::Function(FuncKind::Variadic { fixed_params, va_name, body }),
                ..
            } => {
                let mut params = fixed_params.clone();
                params.push(match va_name {
                    Some(name) => format!("{name}..."),
                    None => "...".to_owned(),
                });
                Some(format!(
                    "#define {name}({}){}\n",
                    params.join(","),
                    dump_var_items(body, fixed_params, va_name.as_deref())
                ))
            }
        }
    }

    /// Parse and validate everything after the macro name on a `#define` line.
    pub fn parse(rest: &[PPToken]) -> Result<Self> {
        let mut cur = Cursor::new(rest);
        // 6.10.5: an immediately-adjacent `(` opens a function-like macro.
        if let Some(lparen) = cur.next_if(|t| t.is_punct(Punct::LParen) && !t.ws) {
            let (params, variadic) = parse_param_list(&mut cur, lparen)?;
            let body_tokens = cur.rest();
            let identity = build_identity(body_tokens);
            let kind = if let Some(va_name) = variadic {
                let body = parse_var_body(body_tokens, &params, va_name.as_deref())?;
                UserKind::Function(FuncKind::Variadic { fixed_params: params, va_name, body })
            } else {
                let body = parse_fixed_body(body_tokens, &params)?;
                UserKind::Function(FuncKind::Fixed { params, body })
            };
            return Ok(Self(MacroBody::User { kind, identity }));
        }

        let Some(first) = cur.peek() else {
            return Ok(Self(MacroBody::User {
                kind: UserKind::Object(Vec::new()),
                identity: Vec::new(),
            }));
        };
        // 6.10.5p3: white space is required between the identifier and a
        // non-empty replacement list of an object-like macro.
        if !first.ws {
            return Err(first
                .err("whitespace is required after object-like macro name")
                .into());
        }
        let identity = build_identity(rest);
        let body = parse_object_body(rest)?;
        Ok(Self(MacroBody::User {
            kind: UserKind::Object(body),
            identity,
        }))
    }

    /// 6.10.5p2: identical kind, parameter count/spellings, and replacement list.
    pub fn is_identical_to(&self, other: &Self) -> bool {
        let (
            MacroBody::User { kind: a_kind, identity: a_id },
            MacroBody::User { kind: b_kind, identity: b_id },
        ) = (&self.0, &other.0)
        else {
            return false;
        };
        if a_id != b_id {
            return false;
        }
        match (a_kind, b_kind) {
            (UserKind::Object(_), UserKind::Object(_)) => true,
            (
                UserKind::Function(FuncKind::Fixed { params: a, .. }),
                UserKind::Function(FuncKind::Fixed { params: b, .. }),
            ) => a == b,
            (
                UserKind::Function(FuncKind::Variadic { fixed_params: a, va_name: an, .. }),
                UserKind::Function(FuncKind::Variadic { fixed_params: b, va_name: bn, .. }),
            ) => a == b && an == bn,
            _ => false,
        }
    }
}

/// 6.10.5p2: leading whitespace before token 0 is not part of the replacement list.
fn build_identity(tokens: &[PPToken]) -> Vec<IdentityToken> {
    tokens
        .iter()
        .enumerate()
        .map(|(idx, tok)| IdentityToken {
            kind: tok.kind,
            text: tok.text.clone(),
            ws: idx > 0 && tok.ws,
        })
        .collect()
}

/// Parse `( params_opt )` or `( params , ... )` after `(` has been consumed.
/// Enforces 6.10.5p5-p6 (unique identifiers, no `__VA_ARGS__`/`__VA_OPT__`,
/// `...` only last).
fn parse_param_list(
    cur: &mut Cursor<'_>,
    lparen: &PPToken,
) -> Result<(Vec<String>, Option<Option<String>>)> {
    let mut params: Vec<String> = Vec::new();
    match cur.peek() {
        None => return Err(lparen.err("unterminated macro parameter list").into()),
        Some(tok) if tok.is_punct(Punct::RParen) => {
            cur.next();
            return Ok((params, None));
        }
        Some(tok) if tok.is_punct(Punct::Ellipsis) => {
            cur.next();
            expect_param_rparen(cur, tok)?;
            return Ok((params, Some(None)));
        }
        Some(_) => {}
    }

    loop {
        let Some(tok) = cur.next() else {
            return Err(lparen.err("unterminated macro parameter list").into());
        };
        if tok.kind != PPKind::Ident {
            return Err(tok.err("expected macro parameter name").into());
        }
        if tok.text == VA_ARGS || tok.text == VA_OPT {
            return Err(tok
                .err(format!(
                    "`{}` cannot be used as a macro parameter name",
                    tok.text
                ))
                .into());
        }
        if params.iter().any(|p| p == &tok.text) {
            return Err(tok
                .err(format!("duplicate macro parameter `{}`", tok.text))
                .into());
        }
        params.push(tok.text.clone());

        let Some(sep) = cur.next() else {
            return Err(lparen.err("unterminated macro parameter list").into());
        };
        if sep.is_punct(Punct::RParen) {
            return Ok((params, None));
        }
        // The GNU named variadic parameter: `args...` after a comma or alone.
        if sep.is_punct(Punct::Ellipsis) {
            let name = params.pop().expect("a parameter precedes `...`");
            expect_param_rparen(cur, sep)?;
            return Ok((params, Some(Some(name))));
        }
        if !sep.is_punct(Punct::Comma) {
            return Err(sep
                .err("expected `,` or `)` in macro parameter list")
                .into());
        }
        // After `,`, expect either `...` followed by `)` or another parameter.
        if let Some(dots) = cur.next_if(|t| t.is_punct(Punct::Ellipsis)) {
            expect_param_rparen(cur, dots)?;
            return Ok((params, Some(None)));
        }
    }
}

fn expect_param_rparen(cur: &mut Cursor<'_>, dots: &PPToken) -> Result<()> {
    match cur.next() {
        Some(tok) if tok.is_punct(Punct::RParen) => Ok(()),
        Some(tok) => Err(tok
            .err("expected `)` after `...` in macro parameter list")
            .into()),
        None => Err(dots.err("unterminated macro parameter list").into()),
    }
}

/// Parse a sequence of `Item<A>`, enforcing 6.10.5.3p1 (no leading, trailing,
/// or consecutive `##`) and recording each item's leading white space in one
/// place for every replacement-list context.
fn parse_items<A>(
    tokens: &[PPToken],
    context: &str,
    mut parse_atom: impl FnMut(&PPToken, &mut Cursor<'_>) -> Result<A>,
) -> Result<Vec<Item<A>>> {
    let mut cur = Cursor::new(tokens);
    let mut items = Vec::new();
    let mut is_first = true;

    while let Some(tok) = cur.next() {
        if tok.is_punct(Punct::HashHash) {
            return Err(tok
                .err(format!("`##` cannot appear at either end of {context}"))
                .into());
        }
        let ws = !is_first && tok.ws;
        is_first = false;
        let first = parse_atom(tok, &mut cur)?;

        let kind = if let Some(first_op) = cur.next_if(|t| t.is_punct(Punct::HashHash)) {
            let second_atom = parse_paste_rhs(&mut cur, first_op, context, &mut parse_atom)?;
            let mut rest = Vec::new();
            while let Some(next_op) = cur.next_if(|t| t.is_punct(Punct::HashHash)) {
                let atom = parse_paste_rhs(&mut cur, next_op, context, &mut parse_atom)?;
                rest.push((next_op.span.clone(), atom));
            }
            ItemKind::Paste(PasteChain {
                first,
                second: (first_op.span.clone(), second_atom),
                rest,
            })
        } else {
            ItemKind::Single(first)
        };
        items.push(Item { ws, kind });
    }
    Ok(items)
}

fn parse_paste_rhs<A>(
    cur: &mut Cursor<'_>,
    op: &PPToken,
    context: &str,
    parse_atom: &mut impl FnMut(&PPToken, &mut Cursor<'_>) -> Result<A>,
) -> Result<A> {
    match cur.next() {
        None => Err(op
            .err(format!("`##` cannot appear at either end of {context}"))
            .into()),
        Some(tok) if tok.is_punct(Punct::HashHash) => {
            Err(tok.err("unexpected `##` after `##`").into())
        }
        Some(tok) => parse_atom(tok, cur),
    }
}

fn parse_object_body(tokens: &[PPToken]) -> Result<Vec<Item<PPToken>>> {
    parse_items(tokens, "a replacement list", |tok, _| {
        reject_variadic_idents(tok)?;
        Ok(strip_ws(tok))
    })
}

/// 6.10.5p5: `__VA_ARGS__` and `__VA_OPT__` shall occur only in variadic macros.
fn reject_variadic_idents(tok: &PPToken) -> Result<()> {
    if tok.kind == PPKind::Ident && (tok.text == VA_ARGS || tok.text == VA_OPT) {
        return Err(tok
            .err(format!(
                "`{}` can only appear in a variadic macro",
                tok.text
            ))
            .into());
    }
    Ok(())
}

fn parse_fixed_body(
    tokens: &[PPToken],
    params: &[String],
) -> Result<Vec<Item<BaseAtom<ParamIdx>>>> {
    parse_items(tokens, "a replacement list", |tok, cur| {
        parse_base_atom(tok, cur, |t| {
            reject_variadic_idents(t)?;
            Ok(find_fixed_param(params, t))
        })
    })
}

fn parse_var_body(
    tokens: &[PPToken],
    fixed_params: &[String],
    va_name: Option<&str>,
) -> Result<Vec<Item<VarAtom>>> {
    parse_items(tokens, "a replacement list", |tok, cur| {
        // 6.10.5.2p1: `#` may stringize a parameter, `__VA_ARGS__`, or `__VA_OPT__(...)`.
        if tok.is_punct(Punct::Hash) {
            let Some(target) = cur.next() else {
                return Err(tok.err("`#` must be followed by a macro parameter").into());
            };
            if target.kind == PPKind::Ident && target.text == VA_OPT {
                let body = parse_va_opt_body(cur, target, fixed_params, va_name)?;
                return Ok(VarAtom::StringizeVaOpt { body, span: tok.span.clone() });
            }
            let Some(param) = resolve_var_param(fixed_params, va_name, target) else {
                return Err(target
                    .err("`#` must be followed by a macro parameter")
                    .into());
            };
            return Ok(VarAtom::Base(BaseAtom::Stringize {
                param,
                span: tok.span.clone(),
            }));
        }
        if tok.kind == PPKind::Ident && tok.text == VA_OPT {
            let body = parse_va_opt_body(cur, tok, fixed_params, va_name)?;
            return Ok(VarAtom::VaOpt(body));
        }
        let atom = parse_base_atom(tok, cur, |t| {
            Ok(resolve_var_param(fixed_params, va_name, t))
        })?;
        Ok(VarAtom::Base(atom))
    })
}

fn parse_va_opt_body(
    cur: &mut Cursor<'_>,
    va_opt: &PPToken,
    fixed_params: &[String],
    va_name: Option<&str>,
) -> Result<Vec<Item<BaseAtom<VaParam>>>> {
    let lparen = match cur.next() {
        Some(tok) if tok.is_punct(Punct::LParen) => tok,
        Some(tok) => return Err(tok.err("`__VA_OPT__` must be followed by `(`").into()),
        None => return Err(va_opt.err("`__VA_OPT__` must be followed by `(`").into()),
    };
    let inner = cur.take_balanced(lparen, "unterminated `__VA_OPT__`")?;
    parse_items(inner, "`__VA_OPT__`", |tok, inner_cur| {
        parse_base_atom(tok, inner_cur, |t| {
            // 6.10.5.1p3: `__VA_OPT__` shall not appear inside `__VA_OPT__`.
            if t.kind == PPKind::Ident && t.text == VA_OPT {
                return Err(t
                    .err("`__VA_OPT__` cannot appear inside `__VA_OPT__`")
                    .into());
            }
            Ok(resolve_var_param(fixed_params, va_name, t))
        })
    })
}

/// Shared atom parser for fixed-macro bodies and `__VA_OPT__` bodies.
fn parse_base_atom<P>(
    tok: &PPToken,
    cur: &mut Cursor<'_>,
    mut resolve_param: impl FnMut(&PPToken) -> Result<Option<P>>,
) -> Result<BaseAtom<P>> {
    if tok.is_punct(Punct::Hash) {
        let Some(target) = cur.next() else {
            return Err(tok.err("`#` must be followed by a macro parameter").into());
        };
        let Some(param) = resolve_param(target)? else {
            return Err(target
                .err("`#` must be followed by a macro parameter")
                .into());
        };
        return Ok(BaseAtom::Stringize { param, span: tok.span.clone() });
    }
    if let Some(param) = resolve_param(tok)? {
        return Ok(BaseAtom::Param(param));
    }
    Ok(BaseAtom::Literal(strip_ws(tok)))
}

fn find_fixed_param(params: &[String], tok: &PPToken) -> Option<ParamIdx> {
    if tok.kind != PPKind::Ident {
        return None;
    }
    params.iter().position(|p| p == &tok.text).map(ParamIdx)
}

fn resolve_var_param(
    fixed_params: &[String],
    va_name: Option<&str>,
    tok: &PPToken,
) -> Option<VaParam> {
    if tok.kind != PPKind::Ident {
        return None;
    }
    // In a GNU named variadic macro the name (`args`) is the parameter and
    // `__VA_ARGS__` is an ordinary identifier, as gcc and clang expand it.
    match va_name {
        Some(name) if tok.text == name => return Some(VaParam::Named),
        Some(_) => {}
        None if tok.text == VA_ARGS => return Some(VaParam::VaArgs),
        None => {}
    }
    find_fixed_param(fixed_params, tok).map(VaParam::Fixed)
}

// Whether an atom is the variadic parameter (`__VA_ARGS__` or the GNU
// named one), for the `, ## args` comma-swallowing extension in
// `eval_items`.
trait VaPaste {
    fn is_va_param(&self) -> bool;
}

impl VaPaste for VarAtom {
    fn is_va_param(&self) -> bool {
        matches!(
            self,
            VarAtom::Base(BaseAtom::Param(VaParam::VaArgs | VaParam::Named))
        )
    }
}

impl VaPaste for BaseAtom<VaParam> {
    fn is_va_param(&self) -> bool {
        matches!(self, BaseAtom::Param(VaParam::VaArgs | VaParam::Named))
    }
}

impl VaPaste for BaseAtom<ParamIdx> {
    fn is_va_param(&self) -> bool {
        false
    }
}

impl VaPaste for PPToken {
    fn is_va_param(&self) -> bool {
        false
    }
}

/// Output of macro substitution or expansion: tokens together with any
/// pending trailing white space left behind when a spaced item or invocation
/// expanded to zero tokens (N3220 6.10.5.1, 6.10.5.2p2).
#[derive(Clone, Default)]
struct TokenSeq {
    tokens: Vec<PPToken>,
    trailing_ws: bool,
}

impl TokenSeq {
    fn single(tok: PPToken) -> Self {
        Self { tokens: vec![tok], trailing_ws: false }
    }

    fn push(&mut self, leading_ws: bool, mut seq: TokenSeq) {
        let ws = self.trailing_ws || leading_ws;
        if let Some(first) = seq.tokens.first_mut() {
            first.ws |= ws;
            self.tokens.extend(seq.tokens);
            self.trailing_ws = seq.trailing_ws;
        } else {
            self.trailing_ws = ws || seq.trailing_ws;
        }
    }
}

/// One invocation argument, lazily prescanned on first normal-substitution use
/// so unused, stringized, and pasted arguments are never prescanned (6.10.5.1p1).
struct ArgSlot {
    raw: Vec<PPToken>,
    expanded: Option<TokenSeq>,
}

impl ArgSlot {
    fn new(mut raw: Vec<PPToken>) -> Self {
        // 6.10.5.2p2: whitespace before the first token of an argument is not
        // part of the argument.
        if let Some(first) = raw.first_mut() {
            first.ws = false;
        }
        Self { raw, expanded: None }
    }

    fn raw(&self) -> &[PPToken] {
        &self.raw
    }

    fn expanded(
        &mut self,
        macros: &Macros,
        loc: &dyn ExpansionLoc,
        depth: usize,
        call_span: &Span,
    ) -> Result<&TokenSeq> {
        if let Some(ref seq) = self.expanded {
            return Ok(seq);
        }
        if depth >= MAX_MACRO_DEPTH {
            return Err(call_span
                .clone()
                .into_error(anyhow::anyhow!(
                    "macro argument nesting exceeds {MAX_MACRO_DEPTH}"
                ))
                .into());
        }
        let seq = expand_seq(&self.raw, macros, loc, depth + 1)?;
        Ok(self.expanded.insert(seq))
    }
}

trait ArgLookup<P> {
    fn slot(&mut self, param: P) -> &mut ArgSlot;
}

struct FixedArgs {
    slots: Vec<ArgSlot>,
}

impl ArgLookup<ParamIdx> for FixedArgs {
    fn slot(&mut self, param: ParamIdx) -> &mut ArgSlot {
        self.slots
            .get_mut(param.0)
            .expect("ParamIdx validated against fixed param count")
    }
}

struct VarArgs {
    fixed: Vec<ArgSlot>,
    va: ArgSlot,
    va_omitted: bool,
}

impl ArgLookup<VaParam> for VarArgs {
    fn slot(&mut self, param: VaParam) -> &mut ArgSlot {
        match param {
            VaParam::Fixed(idx) => self
                .fixed
                .get_mut(idx.0)
                .expect("ParamIdx validated against fixed param count"),
            VaParam::VaArgs | VaParam::Named => &mut self.va,
        }
    }
}

/// Yields top-level comma-separated argument slices inside a balanced `( ... )`
/// invocation (N3220 6.10.5p11), keeping nested parenthesized commas intact.
struct ArgSlices<'a> {
    rest: Option<&'a [PPToken]>,
}

impl<'a> ArgSlices<'a> {
    fn new(inner: &'a [PPToken]) -> Self {
        Self { rest: Some(inner) }
    }

    fn remainder(self) -> Option<&'a [PPToken]> {
        self.rest
    }
}

impl<'a> Iterator for ArgSlices<'a> {
    type Item = &'a [PPToken];

    fn next(&mut self) -> Option<Self::Item> {
        let tokens = self.rest?;
        let mut depth: usize = 0;
        for (i, tok) in tokens.iter().enumerate() {
            if tok.is_punct(Punct::LParen) {
                depth += 1;
            } else if tok.is_punct(Punct::RParen) {
                depth = depth.saturating_sub(1);
            } else if depth == 0 && tok.is_punct(Punct::Comma) {
                self.rest = Some(&tokens[i + 1..]);
                return Some(&tokens[..i]);
            }
        }
        self.rest = None;
        Some(tokens)
    }
}

/// Collect and arity-check arguments for a non-variadic function-like macro
/// (6.10.5p4).
fn collect_fixed_args(
    inner: Vec<PPToken>,
    expected: usize,
    name_tok: &PPToken,
) -> Result<FixedArgs> {
    if inner.is_empty() {
        return match expected {
            0 => Ok(FixedArgs { slots: Vec::new() }),
            1 => Ok(FixedArgs { slots: vec![ArgSlot::new(Vec::new())] }),
            _ => Err(too_few_args(name_tok, expected, 0)),
        };
    }

    let slices: Vec<&[PPToken]> = ArgSlices::new(&inner).collect();
    match slices.len().cmp(&expected) {
        std::cmp::Ordering::Less => Err(too_few_args(name_tok, expected, slices.len())),
        std::cmp::Ordering::Greater => Err(too_many_args(name_tok, expected, slices.len())),
        std::cmp::Ordering::Equal => {
            let slots = if expected == 1 {
                vec![ArgSlot::new(inner)]
            } else {
                slices
                    .into_iter()
                    .map(|s| ArgSlot::new(s.to_vec()))
                    .collect()
            };
            Ok(FixedArgs { slots })
        }
    }
}

/// Collect and arity-check arguments for a variadic function-like macro.
/// 6.10.5p4 allows omitting the variable arguments (and their leading comma);
/// 6.10.5p12 merges all trailing arguments *with their original commas*.
fn collect_var_args(inner: &[PPToken], fixed_count: usize, name_tok: &PPToken) -> Result<VarArgs> {
    if inner.is_empty() && fixed_count > 1 {
        return Err(too_few_args(name_tok, fixed_count, 0));
    }

    let mut slices = ArgSlices::new(inner);
    let mut fixed = Vec::with_capacity(fixed_count);
    for _ in 0..fixed_count {
        let Some(arg) = slices.next() else {
            return Err(too_few_args(name_tok, fixed_count, fixed.len()));
        };
        fixed.push(ArgSlot::new(arg.to_vec()));
    }
    let remainder = slices.remainder();
    let va_omitted = remainder.is_none() || inner.is_empty();
    let va = ArgSlot::new(remainder.unwrap_or(&[]).to_vec());
    Ok(VarArgs { fixed, va, va_omitted })
}

fn too_few_args(name_tok: &PPToken, expected: usize, got: usize) -> anyhow::Error {
    name_tok
        .err(format!(
            "too few arguments to macro `{}`: expected {expected}, got {got}",
            name_tok.text
        ))
        .into()
}

fn too_many_args(name_tok: &PPToken, expected: usize, got: usize) -> anyhow::Error {
    name_tok
        .err(format!(
            "too many arguments to macro `{}`: expected {expected}, got {got}",
            name_tok.text
        ))
        .into()
}

#[derive(Clone, Copy)]
enum EvalMode {
    Normal,
    Paste,
}

/// Evaluate a sequence of `Item<A>`, applying `##` left-to-right on every
/// `PasteChain`, handling placemarkers (empty token lists), and transferring
/// white space through `TokenSeq::push`.
fn eval_items<A: VaPaste>(
    items: &[Item<A>],
    call_span: &Span,
    mode: LangMode,
    swallow_va_comma: bool,
    eval_atom: &mut impl FnMut(&A, EvalMode) -> Result<TokenSeq>,
) -> Result<TokenSeq> {
    let mut out = TokenSeq::default();
    for item in items {
        let mut swallowed_comma = false;
        let produced = match &item.kind {
            ItemKind::Single(atom) => eval_atom(atom, EvalMode::Normal)?,
            ItemKind::Paste(chain) => {
                let mut acc = eval_atom(&chain.first, EvalMode::Paste)?;
                for (op_span, rhs_atom) in std::iter::once(&chain.second).chain(&chain.rest) {
                    let rhs_is_va = rhs_atom.is_va_param();
                    let rhs = eval_atom(rhs_atom, EvalMode::Paste)?;
                    // GNU `, ## __VA_ARGS__` deletes the comma for omitted
                    // arguments and otherwise leaves the tokens unpasted.
                    if rhs_is_va && acc.tokens.len() == 1 && acc.tokens[0].is_punct(Punct::Comma) {
                        if swallow_va_comma {
                            acc = TokenSeq::default();
                            swallowed_comma = true;
                        } else if !rhs.tokens.is_empty() {
                            acc.tokens.extend(rhs.tokens);
                            acc.trailing_ws = rhs.trailing_ws;
                        }
                        continue;
                    }
                    acc = paste_sequences(acc, op_span, call_span, mode, rhs)?;
                }
                acc
            }
        };
        out.push(item.ws && !swallowed_comma, produced);
    }
    Ok(out)
}

fn eval_base_atom<P: Copy>(
    atom: &BaseAtom<P>,
    mode: EvalMode,
    args: &mut impl ArgLookup<P>,
    macros: &Macros,
    loc: &dyn ExpansionLoc,
    depth: usize,
    call_span: &Span,
) -> Result<TokenSeq> {
    match atom {
        BaseAtom::Literal(tok) => {
            let mut tok = tok.clone();
            tok.span = call_span.clone();
            Ok(TokenSeq::single(tok))
        }
        BaseAtom::Param(param) => match mode {
            EvalMode::Paste => {
                Ok(TokenSeq { tokens: args.slot(*param).raw().to_vec(), trailing_ws: false })
            }
            EvalMode::Normal => Ok(args
                .slot(*param)
                .expanded(macros, loc, depth, call_span)?
                .clone()),
        },
        BaseAtom::Stringize { param, span } => {
            let raw = args.slot(*param).raw();
            Ok(TokenSeq::single(stringize_tokens(raw, span, call_span)?))
        }
    }
}

fn eval_var_atom(
    atom: &VarAtom,
    mode: EvalMode,
    args: &mut VarArgs,
    macros: &Macros,
    loc: &dyn ExpansionLoc,
    depth: usize,
    call_span: &Span,
) -> Result<TokenSeq> {
    match atom {
        VarAtom::Base(base) => eval_base_atom(base, mode, args, macros, loc, depth, call_span),
        VarAtom::VaOpt(body) => eval_va_opt(body, args, macros, loc, depth, call_span),
        VarAtom::StringizeVaOpt { body, span } => {
            let seq = eval_va_opt(body, args, macros, loc, depth, call_span)?;
            Ok(TokenSeq::single(stringize_tokens(
                &seq.tokens,
                span,
                call_span,
            )?))
        }
    }
}

/// 6.10.5.1p1, p5: `__VA_OPT__` expands its content iff the macro-replaced
/// variable arguments contain at least one preprocessing token; otherwise it
/// produces a placemarker (0 tokens).
fn eval_va_opt(
    body: &[Item<BaseAtom<VaParam>>],
    args: &mut VarArgs,
    macros: &Macros,
    loc: &dyn ExpansionLoc,
    depth: usize,
    call_span: &Span,
) -> Result<TokenSeq> {
    if args
        .va
        .expanded(macros, loc, depth, call_span)?
        .tokens
        .is_empty()
    {
        return Ok(TokenSeq::default());
    }
    eval_items(body, call_span, loc.mode(), false, &mut |a, mode| {
        eval_base_atom(a, mode, args, macros, loc, depth, call_span)
    })
}

/// 6.10.5.2p2: turn a token sequence into a string literal preprocessing token.
fn stringize_tokens(tokens: &[PPToken], op_span: &Span, call_span: &Span) -> Result<PPToken> {
    let mut text =
        String::with_capacity(2 + tokens.iter().map(|t| t.text.len() + 1).sum::<usize>());
    text.push('"');
    for (idx, tok) in tokens.iter().enumerate() {
        if idx > 0 && tok.ws {
            text.push(' ');
        }
        if matches!(tok.kind, PPKind::StrLit | PPKind::CharConst) {
            for ch in tok.text.chars() {
                if matches!(ch, '\\' | '"') {
                    text.push('\\');
                }
                text.push(ch);
            }
        } else {
            // 6.10.5.3p1: preserve each token's original spelling (e.g.
            // a UCN) even though `text` is normalised for comparison.
            text.push_str(tok.spelling_text());
        }
    }
    text.push('"');

    let chars: Vec<char> = text.chars().collect();
    if !matches!(dfa::scan_string_literal(&chars), dfa::LitScan::Matched(n) if n == chars.len()) {
        return Err(op_span
            .clone()
            .into_error(anyhow::anyhow!(
                "stringizing produced an invalid string literal"
            ))
            .into());
    }

    Ok(PPToken {
        spelling: None,
        text,
        kind: PPKind::StrLit,
        nl: false,
        ws: false,
        span: call_span.clone(),
        hs: HideSet::default(),
    })
}

/// 6.10.5.3p3: concatenate the last token of `lhs` with the first token of
/// `rhs`. Either empty side acts as a placemarker identity element.
fn paste_sequences(
    mut lhs: TokenSeq,
    op_span: &Span,
    call_span: &Span,
    mode: LangMode,
    rhs: TokenSeq,
) -> Result<TokenSeq> {
    let Some(left) = lhs.tokens.pop() else {
        return Ok(rhs);
    };
    let mut rhs_iter = rhs.tokens.into_iter();
    let Some(right) = rhs_iter.next() else {
        lhs.tokens.push(left);
        return Ok(lhs);
    };

    let pasted = paste_pair(&left, &right, op_span, call_span, mode)?;
    lhs.tokens.push(pasted);
    lhs.tokens.extend(rhs_iter);
    lhs.trailing_ws = rhs.trailing_ws;
    Ok(lhs)
}

/// Re-lex `left.text + right.text` and require it to form exactly one valid
/// preprocessing token (6.10.5.3p3).
fn paste_pair(
    left: &PPToken,
    right: &PPToken,
    op_span: &Span,
    call_span: &Span,
    mode: LangMode,
) -> Result<PPToken> {
    let combined = format!("{}{}", left.text, right.text);
    let chars: Vec<char> = combined.chars().collect();
    let (_, kind) = super::lex_pp_token(&chars, super::LexMode::PasteSingle)
        .filter(|&(_, kind)| {
            !(mode.std < Std::C23 && kind == PPKind::CharConst && chars.starts_with(&['u', '8']))
                && !(mode.std < Std::C23 && kind == PPKind::PPNumber && chars.contains(&'\''))
        })
        .ok_or_else(|| {
            op_span.clone().into_error(anyhow::anyhow!(
                "pasting `{}` and `{}` does not give a valid preprocessing token",
                left.text,
                right.text
            ))
        })?;

    let text = if kind == PPKind::Ident {
        dfa::normalize_ident(&chars)
    } else {
        combined
    };
    let joined_spelling = format!("{}{}", left.spelling_text(), right.spelling_text());
    let spelling = (joined_spelling != text).then_some(joined_spelling);

    Ok(PPToken {
        spelling,
        text,
        kind,
        nl: false,
        ws: left.ws,
        span: call_span.clone(),
        hs: left.hs.intersect(&right.hs),
    })
}

fn unterminated_invocation(name_tok: &PPToken) -> anyhow::Error {
    name_tok
        .err(format!(
            "unterminated argument list invoking macro `{}`",
            name_tok.text
        ))
        .into()
}

/// A `_Pragma ( string-literal )` operator met while rescanning a text line
/// (N3220 6.10.9): `op` is the `_Pragma` token, `string` its operand.
pub struct PragmaOp {
    pub op: PPToken,
    pub string: PPToken,
}

pub enum TextStep {
    Pragma(PragmaOp),
    Directive { tokens: Vec<PPToken>, eol_phys: usize, resume: Vec<PPToken> },
    Done,
}

fn pragma_operand_error(at: &PPToken) -> anyhow::Error {
    at.err("`_Pragma` takes a parenthesized string literal")
        .into()
}

/// Expansion of one text line into the output, pulling continuation text
/// lines from its source when a function-like macro invocation or a `_Pragma`
/// operand spans lines (N3220 6.10.5). It stops at each `_Pragma` operator so
/// the caller can execute the pragma, which may change the macro table
/// (`push_macro`/`pop_macro`), before the rest is rescanned.
///
/// Termination (Prosser's hide-set algorithm, 6.10.5.4): the macro table is
/// finite, argument prescanning recurses on strictly shorter token sequences,
/// and every expansion paints its output with the invoked macro's name (after
/// any `##` pasting). Function-like calls intersect `HS(name) ∩ HS(rparen)` so
/// individual hide sets can shrink, but a macro name can drop out only when a
/// call consumes a `)` that originated outside that macro's expansion, which is
/// bounded by the finite surrounding token stream.
pub struct TextExpansion<'a>(Expander<'a>);

impl<'a> TextExpansion<'a> {
    pub fn new(
        initial: &[PPToken],
        source: &'a mut dyn TokenSource,
        loc: &'a dyn ExpansionLoc,
    ) -> Self {
        let mut expander = Expander::new(loc, source, 0);
        expander.push_front(initial);
        Self(expander)
    }

    /// Expand into `out` up to the next `_Pragma` operator, a directive
    /// met inside its operand, or the end of the line.
    pub fn run(&mut self, macros: &Macros, out: &mut Vec<PPToken>) -> Result<TextStep> {
        self.0.run(macros, out)
    }
}

/// Expand a closed token sequence (directive operand) with no continuation
/// lines. Diagnoses any function-like invocation left without its closing `)`.
/// `_Pragma` is not interpreted within directives (as in gcc).
pub fn expand(tokens: &[PPToken], macros: &Macros, loc: &dyn ExpansionLoc) -> Result<Vec<PPToken>> {
    let mut out = Vec::with_capacity(tokens.len());
    let mut source = ClosedSource;
    let mut expander = Expander::new(loc, &mut source, 0);
    expander.push_front(tokens);
    expander.run_plain(macros, &mut out)?;
    Ok(out)
}

// Argument prescan leaves `_Pragma` operators in place: like gcc, they are
// executed when the substituted argument is rescanned (and so once per use).
fn expand_seq(
    tokens: &[PPToken],
    macros: &Macros,
    loc: &dyn ExpansionLoc,
    depth: usize,
) -> Result<TokenSeq> {
    let mut source = ClosedSource;
    let mut expander = Expander::new(loc, &mut source, depth);
    expander.push_front(tokens);
    let mut out = Vec::with_capacity(tokens.len());
    expander.run_plain(macros, &mut out)?;
    Ok(TokenSeq { tokens: out, trailing_ws: expander.trailing_ws })
}

struct CallArgs {
    inner: Vec<PPToken>,
    rparen_hs: HideSet,
}

enum CallScan {
    NotACall,
    Complete(CallArgs),
    Interrupted,
}

enum NextTok {
    Tok(PPToken),
    Directive,
    End,
}

// Progress through `_Pragma ( string-literal )`, carrying the `_Pragma` token
// and then the string literal. The operand tokens are taken after macro
// replacement, as gcc does.
enum PragmaScan {
    LParen(PPToken),
    Str(PPToken),
    RParen(PPToken, PPToken),
}

/// Single macro-expansion engine using a LIFO pending-token stack (top = next
/// token to inspect) feeding an append-only output vector in O(1) amortized
/// time per token push/pop.
struct Expander<'a> {
    loc: &'a dyn ExpansionLoc,
    source: &'a mut dyn TokenSource,
    pending: Vec<PPToken>,
    trailing_ws: bool,
    depth: usize,
    blocked_no_rparen: bool,
    // An unfinished `_Pragma` operator (text lines only, see `run`).
    pragma: Option<PragmaScan>,
    pending_directive: Option<(Vec<PPToken>, usize)>,
}

impl<'a> Expander<'a> {
    fn new(loc: &'a dyn ExpansionLoc, source: &'a mut dyn TokenSource, depth: usize) -> Self {
        Self {
            loc,
            source,
            pending: Vec::new(),
            trailing_ws: false,
            depth,
            blocked_no_rparen: false,
            pragma: None,
            pending_directive: None,
        }
    }

    fn push_front(&mut self, tokens: &[PPToken]) {
        self.pending.extend(tokens.iter().rev().cloned());
    }

    fn push_front_owned(&mut self, mut tokens: Vec<PPToken>) {
        tokens.reverse();
        self.pending.extend(tokens);
    }

    fn pop_or_refill(&mut self) -> NextTok {
        loop {
            if let Some(tok) = self.pending.pop() {
                return NextTok::Tok(tok);
            }
            match self.source.next_tokens() {
                MoreTokens::Tokens(toks) => {
                    if toks.is_empty() {
                        continue;
                    }
                    self.pending.extend(toks.iter().rev().cloned());
                    if self.trailing_ws {
                        if let Some(first) = self.pending.last_mut() {
                            first.ws = true;
                        }
                        self.trailing_ws = false;
                    }
                }
                MoreTokens::Directive => return NextTok::Directive,
                MoreTokens::End => return NextTok::End,
            }
        }
    }

    fn take_call_args(&mut self, name_tok: &PPToken) -> Result<CallScan> {
        if self.blocked_no_rparen {
            return Ok(CallScan::Interrupted);
        }
        let lparen = match self.pop_or_refill() {
            NextTok::Tok(tok) if tok.is_punct(Punct::LParen) => tok,
            NextTok::Tok(tok) => {
                self.pending.push(tok);
                return Ok(CallScan::NotACall);
            }
            NextTok::Directive | NextTok::End => return Ok(CallScan::NotACall),
        };

        let mut inner = Vec::new();
        let mut depth: usize = 1;
        let mut saw_rparen = false;
        loop {
            let tok = match self.pop_or_refill() {
                NextTok::Tok(tok) => tok,
                NextTok::Directive => {
                    self.push_front_owned(inner);
                    self.pending.push(lparen);
                    if !saw_rparen {
                        self.blocked_no_rparen = true;
                    }
                    return Ok(CallScan::Interrupted);
                }
                NextTok::End => return Err(unterminated_invocation(name_tok)),
            };
            if tok.is_punct(Punct::LParen) {
                depth += 1;
            } else if tok.is_punct(Punct::RParen) {
                saw_rparen = true;
                depth -= 1;
                if depth == 0 {
                    return Ok(CallScan::Complete(CallArgs { inner, rparen_hs: tok.hs }));
                }
            }
            inner.push(tok);
        }
    }

    fn push_replacement(&mut self, leading_ws: bool, mut produced: TokenSeq) {
        if self.blocked_no_rparen && produced.tokens.iter().any(|t| t.is_punct(Punct::RParen)) {
            self.blocked_no_rparen = false;
        }
        let carry_ws = if let Some(first) = produced.tokens.first_mut() {
            first.ws |= leading_ws;
            produced.trailing_ws
        } else {
            leading_ws || produced.trailing_ws
        };
        if carry_ws {
            if let Some(next) = self.pending.last_mut() {
                next.ws = true;
            } else {
                self.trailing_ws = true;
            }
        }
        self.push_front_owned(produced.tokens);
    }

    // Expand a text line, interpreting `_Pragma` operators (6.10.9) and
    // stopping after each one, and after any directive met inside an
    // operand (the caller executes it, then resumes from `resume`).
    fn run(&mut self, macros: &Macros, out: &mut Vec<PPToken>) -> Result<TextStep> {
        while let Some(tok) = self.next_scanned()? {
            if let Some(tok) = self.replace(macros, tok)?
                && let Some(op) = self.emit(tok, out)?
            {
                return Ok(TextStep::Pragma(op));
            }
        }
        Ok(match self.pending_directive.take() {
            Some((tokens, eol_phys)) => {
                TextStep::Directive { tokens, eol_phys, resume: self.pragma_resume() }
            }
            None => TextStep::Done,
        })
    }

    // Tokens re-seeding an unfinished `_Pragma` operand after its
    // interrupting directive has been executed.
    fn pragma_resume(&self) -> Vec<PPToken> {
        let lparen = |op: &PPToken| PPToken {
            spelling: None,
            text: "(".to_owned(),
            kind: PPKind::Punct,
            nl: false,
            ws: false,
            span: op.span.clone(),
            hs: HideSet::default(),
        };
        match &self.pragma {
            Some(PragmaScan::LParen(op)) => vec![op.clone()],
            Some(PragmaScan::Str(op)) => vec![op.clone(), lparen(op)],
            Some(PragmaScan::RParen(op, string)) => vec![op.clone(), lparen(op), string.clone()],
            None => Vec::new(),
        }
    }

    // Expand without interpreting `_Pragma`: directive operands and argument
    // prescan. This loop is on the prescan recursion path, so it stays lean.
    fn run_plain(&mut self, macros: &Macros, out: &mut Vec<PPToken>) -> Result<()> {
        while let Some(tok) = self.pending.pop() {
            if let Some(tok) = self.replace(macros, tok)? {
                out.push(tok);
            }
        }
        Ok(())
    }

    fn next_scanned(&mut self) -> Result<Option<PPToken>> {
        if let Some(tok) = self.pending.pop() {
            return Ok(Some(tok));
        }
        let Some(PragmaScan::LParen(op) | PragmaScan::Str(op) | PragmaScan::RParen(op, _)) =
            &self.pragma
        else {
            return Ok(None);
        };
        // An unfinished `_Pragma` operand may continue on following lines.
        let op = op.clone();
        match self.pop_or_refill() {
            NextTok::Tok(tok) => Ok(Some(tok)),
            // gcc executes such a directive and continues the operand after it
            NextTok::Directive => match self.source.take_directive() {
                Some(directive) => {
                    self.pending_directive = Some(directive);
                    Ok(None)
                }
                None => Err(op
                    .err("a directive within a `_Pragma` operand is not yet supported (TBD)")
                    .into()),
            },
            NextTok::End => Err(pragma_operand_error(&op)),
        }
    }

    // Output a token that is not macro-replaced, or consume it into a
    // `_Pragma` operator, returning the operator once complete (6.10.9).
    fn emit(&mut self, tok: PPToken, out: &mut Vec<PPToken>) -> Result<Option<PragmaOp>> {
        let scan = match (self.pragma.take(), tok) {
            (None, tok) if tok.kind == PPKind::Ident && tok.text == PRAGMA_OP => {
                PragmaScan::LParen(tok)
            }
            (None, tok) => {
                out.push(tok);
                return Ok(None);
            }
            (Some(PragmaScan::LParen(op)), tok) if tok.is_punct(Punct::LParen) => {
                PragmaScan::Str(op)
            }
            (Some(PragmaScan::Str(op)), tok) if tok.kind == PPKind::StrLit => {
                PragmaScan::RParen(op, tok)
            }
            (Some(PragmaScan::RParen(op, string)), tok) if tok.is_punct(Punct::RParen) => {
                return Ok(Some(PragmaOp { op, string }));
            }
            (Some(_), tok) => return Err(pragma_operand_error(&tok)),
        };
        self.pragma = Some(scan);
        Ok(None)
    }

    // Macro-replace `name_tok` if it names a macro to expand here, pushing the
    // replacement back for rescanning; otherwise return it for output.
    fn replace(&mut self, macros: &Macros, name_tok: PPToken) -> Result<Option<PPToken>> {
        if name_tok.kind != PPKind::Ident || name_tok.hs.hides(&name_tok.text) {
            return Ok(Some(name_tok));
        }
        // gcc evaluates `__has_attribute` / `__has_c_attribute` /
        // `__has_builtin` during macro expansion, in text lines as well
        // as directives.
        if matches!(
            name_tok.text.as_str(),
            HAS_ATTRIBUTE | HAS_C_ATTRIBUTE | HAS_BUILTIN
        ) {
            let CallScan::Complete(call) = self.take_call_args(&name_tok)? else {
                return Ok(Some(name_tok));
            };
            // The operand is macro-expanded first, as in gcc.
            let inner = expand_seq(&call.inner, macros, self.loc, self.depth + 1)?;
            let value = if name_tok.text == HAS_BUILTIN {
                has_builtin_value(&name_tok, &inner.tokens, self.loc.mode())?
            } else {
                has_attribute_value(&name_tok, &inner.tokens)?
            };
            let leading_ws = name_tok.ws;
            let hs = name_tok.hs.intersect(&call.rparen_hs).with(&name_tok.text);
            let mut produced = TokenSeq::single(PPToken {
                spelling: None,
                text: value.to_string(),
                kind: PPKind::PPNumber,
                nl: false,
                ws: false,
                span: name_tok.span.clone(),
                hs: HideSet::default(),
            });
            for token in &mut produced.tokens {
                token.nl = false;
                token.hs = token.hs.union(&hs);
            }
            self.push_replacement(leading_ws, produced);
            return Ok(None);
        }
        let Some(def) = macros.get(&name_tok.text) else {
            return Ok(Some(name_tok));
        };

        let leading_ws = name_tok.ws;
        let call_span = name_tok.span.clone();
        let (hs, mut produced) = match &def.0 {
            MacroBody::Predefined(pre) => {
                let (kind, text) = match pre {
                    Predefined::Fixed { kind, text } => (*kind, text.clone()),
                    Predefined::Line => (PPKind::PPNumber, self.loc.line(&call_span).to_string()),
                    Predefined::File => (PPKind::StrLit, self.loc.file().to_owned()),
                    Predefined::Counter(cell) => {
                        let value = cell.get();
                        cell.set(value + 1);
                        (PPKind::PPNumber, value.to_string())
                    }
                };
                let hs = name_tok.hs.with(&name_tok.text);
                let tok = PPToken {
                    spelling: None,
                    text,
                    kind,
                    nl: false,
                    ws: false,
                    span: call_span,
                    hs: HideSet::default(),
                };
                (hs, TokenSeq::single(tok))
            }
            MacroBody::User { kind: UserKind::Object(body), .. } => {
                let hs = name_tok.hs.with(&name_tok.text);
                let produced =
                    eval_items(body, &call_span, self.loc.mode(), false, &mut |t, _| {
                        let mut tok = t.clone();
                        tok.span = call_span.clone();
                        Ok(TokenSeq::single(tok))
                    })?;
                (hs, produced)
            }
            MacroBody::User { kind: UserKind::Function(func), .. } => {
                let CallScan::Complete(call) = self.take_call_args(&name_tok)? else {
                    return Ok(Some(name_tok));
                };
                let hs = name_tok.hs.intersect(&call.rparen_hs).with(&name_tok.text);
                let produced = match func {
                    FuncKind::Fixed { params, body } => {
                        let mut args = collect_fixed_args(call.inner, params.len(), &name_tok)?;
                        eval_items(body, &call_span, self.loc.mode(), false, &mut |a, mode| {
                            eval_base_atom(
                                a, mode, &mut args, macros, self.loc, self.depth, &call_span,
                            )
                        })?
                    }
                    FuncKind::Variadic { fixed_params, body, .. } => {
                        let mut args =
                            collect_var_args(&call.inner, fixed_params.len(), &name_tok)?;
                        let mode = self.loc.mode();
                        // With only a variadic parameter, ISO modes count `()`
                        // as one empty argument for comma pasting.
                        let swallow_va_comma =
                            args.va_omitted && (mode.gnu || !fixed_params.is_empty());
                        eval_items(body, &call_span, mode, swallow_va_comma, &mut |a, mode| {
                            eval_var_atom(
                                a, mode, &mut args, macros, self.loc, self.depth, &call_span,
                            )
                        })?
                    }
                };
                (hs, produced)
            }
        };

        // 6.10.5.4: paint every produced token with the invocation hide set, and
        // clear `nl` so macro output can never be mistaken for a directive start.
        for token in &mut produced.tokens {
            token.nl = false;
            token.hs = token.hs.union(&hs);
        }
        self.push_replacement(leading_ws, produced);
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::{super::tests::*, *};
    use crate::types::LangMode;

    /// Parse a full `#define` line (everything after `#`).
    fn parse_def(src: &str) -> Result<Macros> {
        let mut macros = Macros::default();
        for line_src in src.lines().filter(|l| !l.trim().is_empty()) {
            let toks = tokenize(line_src);
            let (directive, operands) = toks.split_first().expect("a `define` line");
            define(&mut macros, directive, operands)?;
        }
        Ok(macros)
    }

    fn macros_of(defs: &[(&str, &str)]) -> Macros {
        let mut macros = Macros::default();
        for (name, body) in defs {
            let line = if body.starts_with('(') {
                format!("define {name}{body}")
            } else if body.is_empty() {
                format!("define {name}")
            } else {
                format!("define {name} {body}")
            };
            let toks = tokenize(&line);
            let (directive, operands) = toks.split_first().expect("a `define` line");
            define(&mut macros, directive, operands)
                .unwrap_or_else(|e| panic!("failed `{line}`: {e}"));
        }
        macros
    }

    struct DummyLoc;
    impl ExpansionLoc for DummyLoc {
        fn line(&self, _: &Span) -> u64 {
            1
        }
        fn file(&self) -> &str {
            "\"<test>\""
        }
    }

    fn expand_str(src: &str, macros: &Macros) -> String {
        let tokens = expand(&tokenize(src), macros, &DummyLoc).unwrap();
        let texts: Vec<_> = tokens.iter().map(|t| t.text.as_str()).collect();
        texts.join(" ")
    }

    fn try_expand_str(src: &str, macros: &Macros) -> Result<String> {
        let tokens = expand(&tokenize(src), macros, &DummyLoc)?;
        let texts: Vec<_> = tokens.iter().map(|t| t.text.as_str()).collect();
        Ok(texts.join(" "))
    }

    #[test]
    fn counter_increments_once_per_expansion() {
        let mut m = macros_of(&[
            ("TWICE", "(x) ((x) + (x))"),
            ("DROP", "(x) 42"),
            ("S", "(x) #x"),
            ("C", "__COUNTER__"),
        ]);
        m.insert("__COUNTER__".to_owned(), MacroDef::predefined_counter());
        assert_eq!(expand_str("__COUNTER__ __COUNTER__", &m), "0 1");
        // a prescanned argument reuses its one value at every use
        assert_eq!(expand_str("TWICE(__COUNTER__)", &m), "( ( 2 ) + ( 2 ) )");
        // stringized, pasted, and unused arguments are never expanded
        assert_eq!(
            expand_str("S(__COUNTER__) DROP(__COUNTER__) __COUNTER__", &m),
            r#""__COUNTER__" 42 3"#
        );
        // an object-like macro mentioning it expands it afresh at each use
        assert_eq!(expand_str("C C", &m), "4 5");
    }

    #[test]
    fn hide_set_self_recursion() {
        let m = macros_of(&[("x", "x")]);
        assert_eq!(expand_str("x", &m), "x");
    }

    #[test]
    fn hide_set_mutual_recursion() {
        let m = macros_of(&[("a", "b"), ("b", "a")]);
        assert_eq!(expand_str("a", &m), "a");
        assert_eq!(expand_str("b", &m), "b");
    }

    #[test]
    fn nested_self_call() {
        let m = macros_of(&[("f", "(x) (x)")]);
        assert_eq!(expand_str("f(f(1))", &m), "( ( 1 ) )");
    }

    #[test]
    fn painted_argument() {
        let m = macros_of(&[("f", "(x) x")]);
        assert_eq!(expand_str("f(f)(1)", &m), "f ( 1 )");
    }

    #[test]
    fn zero_param_function_like() {
        let m = macros_of(&[("F", "() 42")]);
        assert_eq!(expand_str("F() + F", &m), "42 + F");
    }

    #[test]
    fn va_args_order_and_commas() {
        let m = macros_of(&[("F", "(a, ...) f(a, __VA_ARGS__)")]);
        assert_eq!(expand_str("F(1, 2, 3)", &m), "f ( 1 , 2 , 3 )");
    }

    #[test]
    fn va_args_preserves_empty_leading_commas() {
        let m = macros_of(&[
            ("EMPTY", ""),
            ("PICK", "(a, b, c, ...) (c)"),
            ("F", "(...) PICK(__VA_ARGS__, 99)"),
        ]);
        assert_eq!(expand_str("F(EMPTY, EMPTY, 42)", &m), "( 42 )");
    }

    #[test]
    fn va_opt_empty_and_subst() {
        let m = macros_of(&[
            ("EMPTY", ""),
            ("F", "(...) (0 __VA_OPT__(+ 1))"),
            (
                "G",
                "(a, ...) (0 __VA_OPT__(+ a + __VA_ARGS__ + __VA_ARGS__))",
            ),
        ]);
        assert_eq!(expand_str("F()", &m), "( 0 )");
        assert_eq!(expand_str("F(EMPTY)", &m), "( 0 )");
        assert_eq!(expand_str("F(1)", &m), "( 0 + 1 )");
        assert_eq!(expand_str("G(10)", &m), "( 0 )");
        assert_eq!(expand_str("G(10, )", &m), "( 0 )");
        assert_eq!(expand_str("G(10, EMPTY)", &m), "( 0 )");
        assert_eq!(expand_str("G(10, 16)", &m), "( 0 + 10 + 16 + 16 )");
    }

    #[test]
    fn unused_arg_not_prescanned() {
        let m = macros_of(&[("DROP", "(x) 42"), ("NEED2", "(a, b) ((a) + (b))")]);
        assert_eq!(expand_str("DROP(NEED2(1))", &m), "42");
    }

    #[test]
    fn stringizing_basics_and_escaping() {
        let m = macros_of(&[
            ("X", "123"),
            ("S", "(x) #x"),
            ("DS", "(x) %:x"),
            ("XS", "(x) S(x)"),
            ("VS", "(...) #__VA_ARGS__"),
            ("OS", "(a, ...) #__VA_OPT__(a + __VA_ARGS__)"),
            ("OS2", "(a, b, ...) #__VA_OPT__(z + a##b)"),
            ("OS3", "(a, b, ...) #__VA_OPT__(z+a ## b)"),
        ]);
        assert_eq!(expand_str("S()", &m), r#""""#);
        assert_eq!(expand_str("S(X)", &m), r#""X""#);
        assert_eq!(expand_str("DS(X)", &m), r#""X""#);
        assert_eq!(expand_str("XS(X)", &m), r#""123""#);
        assert_eq!(expand_str("S(a   +   b)", &m), r#""a + b""#);
        assert_eq!(expand_str("S(a+b)", &m), r#""a+b""#);
        assert_eq!(expand_str(r#"S("a\nb")"#, &m), r#""\"a\\nb\"""#);
        assert_eq!(expand_str(r#"S('\n')"#, &m), r#""'\\n'""#);
        assert_eq!(expand_str("VS(1, 2, 3)", &m), r#""1, 2, 3""#);
        assert_eq!(expand_str("VS()", &m), r#""""#);
        assert_eq!(expand_str("OS(1)", &m), r#""""#);
        assert_eq!(expand_str("OS(1, 2)", &m), r#""1 + 2""#);
        assert_eq!(expand_str("OS(X, 2)", &m), r#""123 + 2""#);
        assert_eq!(expand_str("OS2(, x, 1)", &m), r#""z + x""#);
        assert_eq!(expand_str("OS3(, x, 1)", &m), r#""z+x""#);
        // 6.10.5.3p1: stringification preserves a UCN's spelling, in
        // both `\u` and `\U` forms, and mixed into an identifier.
        assert_eq!(expand_str(r"S(\u00e9)", &m), r#""\u00e9""#);
        assert_eq!(expand_str(r"S(\U000000e9)", &m), r#""\U000000e9""#);
        assert_eq!(expand_str(r"S(a\u00e9b)", &m), r#""a\u00e9b""#);
        assert_eq!(expand_str("S(é)", &m), "\"é\"");

        // Verify stringized tokens promote cleanly to phase-6 StrLit bytes.
        let toks = expand(
            &tokenize(r#"S("a\nb") S('\'') S(  x   y  )"#),
            &m,
            &DummyLoc,
        )
        .unwrap();
        let promoted = super::super::promote_all(toks, LangMode::default()).unwrap();
        assert_eq!(promoted.len(), 1);
        assert!(matches!(
            &promoted[0].kind,
            super::super::TokenKind::StrLit { value, .. } if value == br#""a\nb"'\''x y"#
        ));
    }

    #[test]
    fn ucn_identifier_compares_by_decoded_char() {
        // Spelling is preserved for stringification, but a macro named
        // with the literal character matches a UCN invocation and vice versa.
        let m = macros_of(&[("é", "42"), ("\\u00e8", "43")]);
        assert_eq!(expand_str(r"\u00e9", &m), "42");
        assert_eq!(expand_str("é", &m), "42");
        assert_eq!(expand_str("è", &m), "43");
        assert_eq!(expand_str(r"\U000000e8", &m), "43");
        // A pasted UCN token likewise stringizes with its spelling.
        let m = macros_of(&[("S", "(x) #x"), ("XS", "(x) S(x)"), ("CAT", "(a, b) a##b")]);
        assert_eq!(expand_str(r"XS(CAT(\u00e9, x))", &m), r#""\u00e9x""#);
        assert_eq!(expand_str(r"XS(CAT(x, \u00e9))", &m), r#""x\u00e9""#);
    }

    #[test]
    fn pasting_basics_placemarkers_and_va_opt() {
        let m = macros_of(&[
            ("OBJ", "foo ## bar"),
            ("CAT", "(a, b) a ## b"),
            ("CAT3", "(a, b, c) a ## b ## c"),
            ("OPT", "(a, ...) a ## __VA_OPT__(_ ## __VA_ARGS__)"),
            ("WIDE", "(s) L ## #s"),
            ("X", "1"),
        ]);
        assert_eq!(expand_str("OBJ", &m), "foobar");
        assert_eq!(expand_str("CAT(a, b)", &m), "ab");
        assert_eq!(expand_str("CAT(X, 2)", &m), "X2");
        assert_eq!(expand_str("CAT(, x)", &m), "x");
        assert_eq!(expand_str("CAT(x, )", &m), "x");
        assert_eq!(expand_str("CAT(, )", &m), "");
        assert_eq!(expand_str("CAT3(a, , b)", &m), "ab");
        assert_eq!(expand_str("CAT(1 + a, b + 2)", &m), "1 + ab + 2");
        assert_eq!(expand_str("CAT(<, =)", &m), "<=");
        assert_eq!(expand_str("CAT3(<, <, =)", &m), "<<=");
        assert_eq!(expand_str("OPT(foo)", &m), "foo");
        assert_eq!(expand_str("OPT(foo, )", &m), "foo");
        assert_eq!(expand_str("OPT(foo, bar)", &m), "foo_bar");
        assert_eq!(expand_str("WIDE(hi)", &m), r#"L"hi""#);
        assert!(try_expand_str("CAT(+, -)", &m).is_err());
        assert!(try_expand_str("CAT(/, /)", &m).is_err());

        // N3220 6.10.5.5 example 4: glue vs xglue with multi-token prescanned arg
        let m4 = macros_of(&[
            ("glue", "(a, b) a ## b"),
            ("xglue", "(a, b) glue(a, b)"),
            ("HIGHLOW", r#""hello""#),
            ("LOW", r#"LOW ", world""#),
        ]);
        assert_eq!(expand_str("glue(HIGH, LOW)", &m4), r#""hello""#);
        assert_eq!(expand_str("xglue(HIGH, LOW)", &m4), r#""hello" ", world""#);

        // N3220 6.10.5.3 example 2: placemarkers across all empty combinations
        let m2 = macros_of(&[("t", "(x, y, z) x ## y ## z")]);
        assert_eq!(
            expand_str(
                "t(1,2,3) t(,4,5) t(6,,7) t(8,9,) t(10,,) t(,11,) t(,,12) t(,,)",
                &m2
            ),
            "123 45 67 89 10 11 12"
        );
    }

    #[test]
    fn definition_constraints() {
        for bad in [
            "define",
            "define 123 1",
            "define defined 1",
            "define FOO+1",
            "define F(",
            "define F(a",
            "define F(a,",
            "define F(1) 2",
            "define F(a, a) a",
            "define F(a,) a",
            "define F(..., a) a",
            "define F(__VA_ARGS__) 1",
            "define F(__VA_OPT__) 1",
            "define O __VA_ARGS__",
            "define O __VA_OPT__(1)",
            "define F(a) __VA_ARGS__",
            "define F(a) __VA_OPT__(1)",
            "define F(...) __VA_OPT__",
            "define F(...) __VA_OPT__ 1",
            "define F(...) __VA_OPT__(1",
            "define F(...) __VA_OPT__(__VA_OPT__(1))",
            "define F(...) __VA_OPT__(## a)",
            "define F(...) __VA_OPT__(a ##)",
            "define F(...) __VA_OPT__(#)",
            "define F(...) __VA_OPT__(#1)",
            "define F(a) #",
            "define F(a) #b",
            "define F(a) #1",
            "define F(a) # ## a",
            "define O ## a",
            "define O a ##",
            "define O ##",
            "define F(a) ## a",
            "define F(a) a ##",
            "define F(a, b) a ## ## b",
        ] {
            let res = parse_def(bad);
            assert!(res.is_err(), "`{bad}` should be rejected");
        }
    }

    #[test]
    fn redefinition_equivalence() {
        // `define` reports whether a differing definition replaced the
        // previous one (the caller warns \"X\" redefined, as gcc does);
        // identical definitions are accepted silently.
        let redefined = |src: &str| -> Vec<bool> {
            let mut macros = Macros::default();
            let mut flags = Vec::new();
            for line_src in src.lines().filter(|l| !l.trim().is_empty()) {
                let toks = tokenize(line_src);
                let (directive, operands) = toks.split_first().expect("a `define` line");
                flags.push(define(&mut macros, directive, operands).expect("define"));
            }
            flags
        };

        // identical definitions succeed silently
        assert_eq!(redefined("define A 1\ndefine A   1"), [false, false]);
        assert_eq!(
            redefined("define F(a,b) a + b\ndefine F( a , b )   a + b"),
            [false, false]
        );
        assert_eq!(redefined("define EMPTY\ndefine EMPTY"), [false, false]);

        // differing definitions replace the old one, reported to the caller
        for src in [
            "define A 1\ndefine A 2",
            "define A 1+2\ndefine A 1 + 2",
            "define A 1\ndefine A() 1",
            "define F(a) a\ndefine F(b) b",
            "define F(a) a\ndefine F(a, ...) a",
            "define F(a) #a\ndefine F(a) %:a",
        ] {
            assert_eq!(redefined(src), [false, true], "`{src}`");
        }
    }

    #[test]
    fn arity_errors() {
        let m = macros_of(&[
            ("Z", "() 1"),
            ("ONE", "(a) (a)"),
            ("TWO", "(a, b) ((a) + (b))"),
            ("VAR2", "(a, b, ...) (a)"),
        ]);
        assert!(try_expand_str("Z(1)", &m).is_err());
        assert!(try_expand_str("ONE(1, 2)", &m).is_err());
        assert!(try_expand_str("TWO()", &m).is_err());
        assert!(try_expand_str("TWO(1)", &m).is_err());
        assert!(try_expand_str("TWO(1, 2, 3)", &m).is_err());
        assert!(try_expand_str("VAR2()", &m).is_err());
        assert!(try_expand_str("VAR2(1)", &m).is_err());
        assert_eq!(expand_str("ONE()", &m), "( )");
        assert_eq!(expand_str("VAR2(1, 2)", &m), "( 1 )");
    }

    #[test]
    fn expansion_whitespace_preservation() {
        let m = macros_of(&[
            ("S", "(x) #x"),
            ("XS", "(x) S(x)"),
            ("N", "null"),
            ("E", ""),
            ("F", "(a) x a+1"),
            ("G", "(a) x a"),
            ("H", "(a) a +1"),
            ("M", "(a) x+a+1"),
            ("V1", "(...) /dev/__VA_OPT__( null )"),
            ("V2", "(...) x __VA_OPT__( y )+1"),
            ("V3", "(a, ...) /dev/__VA_OPT__(x a)+1"),
            ("P", "(a, b) x a ## b+1"),
        ]);
        assert_eq!(expand_str("XS(/dev/N)", &m), r#""/dev/null""#);
        assert_eq!(expand_str("XS(/dev/ N)", &m), r#""/dev/ null""#);
        assert_eq!(expand_str("XS(F())", &m), r#""x +1""#);
        assert_eq!(expand_str("XS(F(y))", &m), r#""x y+1""#);
        assert_eq!(expand_str("XS(G()+1)", &m), r#""x +1""#);
        assert_eq!(expand_str("XS(x E+1)", &m), r#""x +1""#);
        assert_eq!(expand_str("XS(x+H())", &m), r#""x+ +1""#);
        assert_eq!(expand_str("XS(M(y E))", &m), r#""x+y +1""#);
        assert_eq!(expand_str("XS(M(E y))", &m), r#""x+ y+1""#);
        assert_eq!(expand_str("XS(M( E ))", &m), r#""x++1""#);
        assert_eq!(expand_str("XS(V1(1))", &m), r#""/dev/null""#);
        assert_eq!(expand_str("XS(V2())", &m), r#""x +1""#);
        assert_eq!(expand_str("XS(V2(1))", &m), r#""x y+1""#);
        assert_eq!(expand_str("XS(V3(, 1))", &m), r#""/dev/x +1""#);
        assert_eq!(expand_str("XS(P(,))", &m), r#""x +1""#);
        assert_eq!(expand_str("XS(P(, y))", &m), r#""x y+1""#);
    }

    #[test]
    fn unterminated_invocation_vs_deferred_completion() {
        let m = macros_of(&[
            ("F", "(x) ((x) + 1)"),
            ("OPEN", "F("),
            ("G", "(x) F(x"),
            ("LP", " ("),
            ("ID", "(x) x"),
            ("DROP", "(x) 7"),
        ]);
        assert!(try_expand_str("ID(OPEN 41))", &m).is_err());
        assert!(try_expand_str("ID(G(1)))", &m).is_err());
        assert!(try_expand_str("F(1", &m).is_err());
        assert_eq!(expand_str("ID(F)(41)", &m), "( ( 41 ) + 1 )");
        assert_eq!(expand_str("ID(F LP 41))", &m), "( ( 41 ) + 1 )");
        assert_eq!(expand_str("DROP(OPEN 41)", &m), "7");
        assert_eq!(expand_str("ID(F)", &m), "F");
        assert_eq!(expand_str("F", &m), "F");
    }

    #[test]
    fn deep_macro_argument_nesting_is_bounded() {
        let m = macros_of(&[("F", "(x) x")]);
        let deep = format!("{}0{}", "F(".repeat(500), ")".repeat(500));
        let err = try_expand_str(&deep, &m).unwrap_err();
        assert!(
            err.to_string().contains("macro argument nesting exceeds"),
            "{err}"
        );
        assert!(err.downcast_ref::<crate::diagnostic::Error>().is_some());
    }
}
