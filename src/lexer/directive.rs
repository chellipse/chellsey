use std::collections::HashMap;

use anyhow::Result;

use super::{HideSet, PPKind, PPToken, Punct, VA_ARGS, VA_OPT, dfa};
use crate::diagnostic::Span;

const DEFINED: &str = "defined";

/// The macro table, keyed by macro name. Threaded through preprocessing so
/// definitions from an included file apply to its includer.
pub type Macros = HashMap<String, MacroDef>;

/// Presumed line and file provider for `__LINE__` and `__FILE__` expansion
/// (N3220 6.10.10.2).
pub trait ExpansionLoc {
    fn line(&self, span: &Span) -> u64;
    fn file(&self) -> &str;
}

/// Outcome of attempting one macro expansion at a token position.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExpandOutcome {
    Skipped,
    Expanded,
    Unterminated,
}

/// Validated macro definition (6.10.5) or immutable predefined macro
/// (6.10.10.1). Every definition-time constraint (6.10.5, 6.10.5.1, 6.10.5.2,
/// 6.10.5.3) is enforced during construction so expansion is a total function
/// over a well-formed definition and checked arguments.
#[derive(Debug)]
pub struct MacroDef(MacroBody);

#[derive(Debug)]
enum MacroBody {
    User { kind: UserKind, identity: Vec<IdentityToken> },
    Predefined(Predefined),
}

#[derive(Debug)]
enum Predefined {
    Fixed { kind: PPKind, text: String },
    Line,
    File,
}

/// Canonical token for 6.10.5p2 redefinition equivalence: spelling, kind, and
/// white-space separation (normalized to `false` on token 0).
#[derive(Debug, PartialEq, Eq)]
struct IdentityToken {
    kind: PPKind,
    text: String,
    ws: bool,
}

#[derive(Debug)]
enum UserKind {
    Object(Vec<Item<PPToken>>),
    Fixed { params: Vec<String>, body: Vec<Item<BaseAtom<ParamIdx>>> },
    Variadic { fixed_params: Vec<String>, body: Vec<Item<VarAtom>> },
}

/// Validated index into a function-like macro's fixed parameter list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ParamIdx(usize);

/// Parameter reference valid inside a variadic macro (and inside `__VA_OPT__`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VaParam {
    Fixed(ParamIdx),
    VaArgs,
}

/// One replacement-list unit, owning the white-space separation before it in
/// its enclosing sequence (always `false` on index 0, so replacement lists and
/// `__VA_OPT__` bodies never carry definition-site leading white space).
#[derive(Debug)]
struct Item<A> {
    ws: bool,
    kind: ItemKind<A>,
}

/// Standalone atom or `##` paste chain of at least two atoms. Leading,
/// trailing, and consecutive `##` (6.10.5.3p1) are unrepresentable.
#[derive(Debug)]
enum ItemKind<A> {
    Single(A),
    Paste(PasteChain<A>),
}

/// Two or more atoms joined by `##`, carrying each operator's span.
#[derive(Debug)]
struct PasteChain<A> {
    first: A,
    second: (Span, A),
    rest: Vec<(Span, A)>,
}

/// Function-like replacement atom without `__VA_OPT__`, parameterized by the
/// legal parameter reference type (`ParamIdx` in fixed macros, `VaParam` in
/// variadic macros and `__VA_OPT__` bodies). Literal tokens have `ws = false`;
/// enclosing `Item.ws` is the single owner of leading white space.
#[derive(Debug)]
enum BaseAtom<P> {
    Literal(PPToken),
    Param(P),
    Stringize { param: P, span: Span },
}

/// Top-level atom of a variadic function-like macro. `__VA_OPT__` holds
/// `Item<BaseAtom<VaParam>>`, making nested `__VA_OPT__` (6.10.5.1p3)
/// unrepresentable.
#[derive(Debug)]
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
    // 6.10.9p2: `defined` shall not be the subject of `#define` or `#undef`.
    if name_tok.text == DEFINED {
        return Err(name_tok
            .err("`defined` cannot be used as a macro name")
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
pub fn define(macros: &mut Macros, directive: &PPToken, operands: &[PPToken]) -> Result<()> {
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
    if let Some(prev) = macros.get(&name_tok.text) {
        if !prev.is_identical_to(&def) {
            return Err(name_tok
                .err(format!("macro `{}` redefined", name_tok.text))
                .into());
        }
    } else {
        macros.insert(name_tok.text.clone(), def);
    }
    Ok(())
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

    pub fn is_predefined(&self) -> bool {
        matches!(self.0, MacroBody::Predefined(_))
    }

    /// Parse and validate everything after the macro name on a `#define` line.
    pub fn parse(rest: &[PPToken]) -> Result<Self> {
        let mut cur = Cursor::new(rest);
        // 6.10.5: an immediately-adjacent `(` opens a function-like macro.
        if let Some(lparen) = cur.next_if(|t| t.is_punct(Punct::LParen) && !t.ws) {
            let (params, variadic) = parse_param_list(&mut cur, lparen)?;
            let body_tokens = cur.rest();
            let identity = build_identity(body_tokens);
            let kind = if variadic {
                let body = parse_var_body(body_tokens, &params)?;
                UserKind::Variadic { fixed_params: params, body }
            } else {
                let body = parse_fixed_body(body_tokens, &params)?;
                UserKind::Fixed { params, body }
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
            (UserKind::Fixed { params: a, .. }, UserKind::Fixed { params: b, .. }) => a == b,
            (
                UserKind::Variadic { fixed_params: a, .. },
                UserKind::Variadic { fixed_params: b, .. },
            ) => a == b,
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
fn parse_param_list(cur: &mut Cursor<'_>, lparen: &PPToken) -> Result<(Vec<String>, bool)> {
    let mut params: Vec<String> = Vec::new();
    match cur.peek() {
        None => return Err(lparen.err("unterminated macro parameter list").into()),
        Some(tok) if tok.is_punct(Punct::RParen) => {
            cur.next();
            return Ok((params, false));
        }
        Some(tok) if tok.is_punct(Punct::Ellipsis) => {
            cur.next();
            expect_param_rparen(cur, tok)?;
            return Ok((params, true));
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
            return Ok((params, false));
        }
        if !sep.is_punct(Punct::Comma) {
            return Err(sep
                .err("expected `,` or `)` in macro parameter list")
                .into());
        }
        // After `,`, expect either `...` followed by `)` or another parameter.
        if let Some(dots) = cur.next_if(|t| t.is_punct(Punct::Ellipsis)) {
            expect_param_rparen(cur, dots)?;
            return Ok((params, true));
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

fn parse_var_body(tokens: &[PPToken], fixed_params: &[String]) -> Result<Vec<Item<VarAtom>>> {
    parse_items(tokens, "a replacement list", |tok, cur| {
        // 6.10.5.2p1: `#` may stringize a parameter, `__VA_ARGS__`, or `__VA_OPT__(...)`.
        if tok.is_punct(Punct::Hash) {
            let Some(target) = cur.next() else {
                return Err(tok.err("`#` must be followed by a macro parameter").into());
            };
            if target.kind == PPKind::Ident && target.text == VA_OPT {
                let body = parse_va_opt_body(cur, target, fixed_params)?;
                return Ok(VarAtom::StringizeVaOpt { body, span: tok.span.clone() });
            }
            let Some(param) = resolve_var_param(fixed_params, target) else {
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
            let body = parse_va_opt_body(cur, tok, fixed_params)?;
            return Ok(VarAtom::VaOpt(body));
        }
        let atom = parse_base_atom(tok, cur, |t| Ok(resolve_var_param(fixed_params, t)))?;
        Ok(VarAtom::Base(atom))
    })
}

fn parse_va_opt_body(
    cur: &mut Cursor<'_>,
    va_opt: &PPToken,
    fixed_params: &[String],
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
            Ok(resolve_var_param(fixed_params, t))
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

fn resolve_var_param(fixed_params: &[String], tok: &PPToken) -> Option<VaParam> {
    if tok.kind != PPKind::Ident {
        return None;
    }
    if tok.text == VA_ARGS {
        return Some(VaParam::VaArgs);
    }
    find_fixed_param(fixed_params, tok).map(VaParam::Fixed)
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

/// Splice a macro expansion into `tokens[i..i + consumed]`, transferring the
/// invocation's leading white space and any trailing white space from
/// `produced` to the next token (or into `trailing_ws` at the end of `tokens`).
fn splice_expansion(
    tokens: &mut Vec<PPToken>,
    trailing_ws: &mut bool,
    i: usize,
    consumed: usize,
    leading_ws: bool,
    mut produced: TokenSeq,
) {
    let carry_ws = if let Some(first) = produced.tokens.first_mut() {
        first.ws |= leading_ws;
        produced.trailing_ws
    } else {
        leading_ws || produced.trailing_ws
    };
    let next_idx = i + produced.tokens.len();
    tokens.splice(i..i + consumed, produced.tokens);
    if carry_ws {
        if let Some(next) = tokens.get_mut(next_idx) {
            next.ws = true;
        } else {
            *trailing_ws = true;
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

    fn expanded(&mut self, macros: &Macros, loc: &dyn ExpansionLoc) -> Result<&TokenSeq> {
        if let Some(ref seq) = self.expanded {
            return Ok(seq);
        }
        let seq = expand_seq(self.raw.clone(), macros, loc)?;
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
}

impl ArgLookup<VaParam> for VarArgs {
    fn slot(&mut self, param: VaParam) -> &mut ArgSlot {
        match param {
            VaParam::Fixed(idx) => self
                .fixed
                .get_mut(idx.0)
                .expect("ParamIdx validated against fixed param count"),
            VaParam::VaArgs => &mut self.va,
        }
    }
}

/// Collect and arity-check arguments for a non-variadic function-like macro
/// (6.10.5p4).
fn collect_fixed_args(inner: &[PPToken], expected: usize, name_tok: &PPToken) -> Result<FixedArgs> {
    if inner.is_empty() {
        return match expected {
            0 => Ok(FixedArgs { slots: Vec::new() }),
            1 => Ok(FixedArgs { slots: vec![ArgSlot::new(Vec::new())] }),
            _ => Err(too_few_args(name_tok, expected, 0)),
        };
    }

    let mut slots = Vec::new();
    let mut cur = Vec::new();
    let mut depth: usize = 0;
    for tok in inner {
        if tok.is_punct(Punct::LParen) {
            depth += 1;
            cur.push(tok.clone());
        } else if tok.is_punct(Punct::RParen) {
            depth = depth.saturating_sub(1);
            cur.push(tok.clone());
        } else if depth == 0 && tok.is_punct(Punct::Comma) {
            slots.push(ArgSlot::new(std::mem::take(&mut cur)));
        } else {
            cur.push(tok.clone());
        }
    }
    slots.push(ArgSlot::new(cur));

    match slots.len().cmp(&expected) {
        std::cmp::Ordering::Less => Err(too_few_args(name_tok, expected, slots.len())),
        std::cmp::Ordering::Greater => Err(too_many_args(name_tok, expected, slots.len())),
        std::cmp::Ordering::Equal => Ok(FixedArgs { slots }),
    }
}

/// Collect and arity-check arguments for a variadic function-like macro.
/// 6.10.5p4 allows omitting the variable arguments (and their leading comma);
/// 6.10.5p12 merges all trailing arguments *with their original commas*.
fn collect_var_args(inner: &[PPToken], fixed_count: usize, name_tok: &PPToken) -> Result<VarArgs> {
    if inner.is_empty() {
        return match fixed_count {
            0 => Ok(VarArgs { fixed: Vec::new(), va: ArgSlot::new(Vec::new()) }),
            1 => Ok(VarArgs {
                fixed: vec![ArgSlot::new(Vec::new())],
                va: ArgSlot::new(Vec::new()),
            }),
            _ => Err(too_few_args(name_tok, fixed_count, 0)),
        };
    }

    let mut fixed = Vec::with_capacity(fixed_count);
    let mut cur = Vec::new();
    let mut va_tokens = Vec::new();
    let mut depth: usize = 0;

    for tok in inner {
        if fixed.len() == fixed_count {
            va_tokens.push(tok.clone());
            continue;
        }
        if tok.is_punct(Punct::LParen) {
            depth += 1;
            cur.push(tok.clone());
        } else if tok.is_punct(Punct::RParen) {
            depth = depth.saturating_sub(1);
            cur.push(tok.clone());
        } else if depth == 0 && tok.is_punct(Punct::Comma) {
            fixed.push(ArgSlot::new(std::mem::take(&mut cur)));
        } else {
            cur.push(tok.clone());
        }
    }

    if fixed.len() == fixed_count {
        Ok(VarArgs { fixed, va: ArgSlot::new(va_tokens) })
    } else if fixed.len() + 1 == fixed_count {
        fixed.push(ArgSlot::new(cur));
        Ok(VarArgs { fixed, va: ArgSlot::new(Vec::new()) })
    } else {
        Err(too_few_args(name_tok, fixed_count, fixed.len() + 1))
    }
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
fn eval_items<A>(
    items: &[Item<A>],
    call_span: &Span,
    eval_atom: &mut impl FnMut(&A, EvalMode) -> Result<TokenSeq>,
) -> Result<TokenSeq> {
    let mut out = TokenSeq::default();
    for item in items {
        let produced = match &item.kind {
            ItemKind::Single(atom) => eval_atom(atom, EvalMode::Normal)?,
            ItemKind::Paste(chain) => {
                let mut acc = eval_atom(&chain.first, EvalMode::Paste)?;
                for (op_span, rhs_atom) in std::iter::once(&chain.second).chain(&chain.rest) {
                    let rhs = eval_atom(rhs_atom, EvalMode::Paste)?;
                    acc = paste_sequences(acc, op_span, call_span, rhs)?;
                }
                acc
            }
        };
        out.push(item.ws, produced);
    }
    Ok(out)
}

fn eval_base_atom<P: Copy>(
    atom: &BaseAtom<P>,
    mode: EvalMode,
    args: &mut impl ArgLookup<P>,
    macros: &Macros,
    loc: &dyn ExpansionLoc,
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
            EvalMode::Normal => Ok(args.slot(*param).expanded(macros, loc)?.clone()),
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
    call_span: &Span,
) -> Result<TokenSeq> {
    match atom {
        VarAtom::Base(base) => eval_base_atom(base, mode, args, macros, loc, call_span),
        VarAtom::VaOpt(body) => eval_va_opt(body, args, macros, loc, call_span),
        VarAtom::StringizeVaOpt { body, span } => {
            let seq = eval_va_opt(body, args, macros, loc, call_span)?;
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
    call_span: &Span,
) -> Result<TokenSeq> {
    if args.va.expanded(macros, loc)?.tokens.is_empty() {
        return Ok(TokenSeq::default());
    }
    eval_items(body, call_span, &mut |a, mode| {
        eval_base_atom(a, mode, args, macros, loc, call_span)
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
            text.push_str(&tok.text);
        }
    }
    text.push('"');

    let chars: Vec<char> = text.chars().collect();
    if dfa::dfa_string_literal(&chars).ok() != Some(chars.len()) {
        return Err(op_span
            .clone()
            .into_error(anyhow::anyhow!(
                "stringizing produced an invalid string literal"
            ))
            .into());
    }

    Ok(PPToken {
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

    let pasted = paste_pair(&left, &right, op_span, call_span)?;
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
) -> Result<PPToken> {
    let combined = format!("{}{}", left.text, right.text);
    let chars: Vec<char> = combined.chars().collect();
    let len = chars.len();

    let kind = lex_single_pp_token(&chars, len).ok_or_else(|| {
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

    Ok(PPToken {
        text,
        kind,
        nl: false,
        ws: left.ws,
        span: call_span.clone(),
        hs: left.hs.intersect(&right.hs),
    })
}

fn lex_single_pp_token(chars: &[char], len: usize) -> Option<PPKind> {
    let candidates: [(fn(&[char]) -> std::result::Result<usize, String>, PPKind); 6] = [
        (dfa::dfa_identifier, PPKind::Ident),
        (dfa::dfa_pp_number, PPKind::PPNumber),
        (dfa::dfa_character_constant, PPKind::CharConst),
        (dfa::dfa_string_literal, PPKind::StrLit),
        (dfa::dfa_punctuator, PPKind::Punct),
        (dfa::dfa_ucn, PPKind::UCN),
    ];
    for (dfa_fn, kind) in candidates {
        if dfa_fn(chars).ok() == Some(len) {
            return Some(kind);
        }
    }
    None
}

pub fn unterminated_invocation(name_tok: &PPToken) -> anyhow::Error {
    name_tok
        .err(format!(
            "unterminated argument list invoking macro `{}`",
            name_tok.text
        ))
        .into()
}

/// Rescan `tokens` until no expandable macro invocation remains. Terminates
/// because every expansion paints its output: hide sets only grow. Diagnoses
/// any function-like invocation left without its closing `)` (6.10.5p11).
pub fn expand(tokens: &mut Vec<PPToken>, macros: &Macros, loc: &dyn ExpansionLoc) -> Result<()> {
    let mut trailing_ws = false;
    expand_in_place(tokens, &mut trailing_ws, macros, loc)
}

fn expand_seq(
    mut tokens: Vec<PPToken>,
    macros: &Macros,
    loc: &dyn ExpansionLoc,
) -> Result<TokenSeq> {
    let mut trailing_ws = false;
    expand_in_place(&mut tokens, &mut trailing_ws, macros, loc)?;
    Ok(TokenSeq { tokens, trailing_ws })
}

fn expand_in_place(
    tokens: &mut Vec<PPToken>,
    trailing_ws: &mut bool,
    macros: &Macros,
    loc: &dyn ExpansionLoc,
) -> Result<()> {
    let mut i = 0;
    while i < tokens.len() {
        match try_expand_at_inner(tokens, trailing_ws, i, macros, loc)? {
            ExpandOutcome::Expanded => {}
            ExpandOutcome::Skipped => i += 1,
            ExpandOutcome::Unterminated => return Err(unterminated_invocation(&tokens[i])),
        }
    }
    Ok(())
}

/// Expand the macro invocation starting at `tokens[i]`, if there is one.
/// Returns `Expanded` when a replacement was spliced (caller rescans from `i`),
/// `Skipped` when `tokens[i]` is not an expandable invocation, or `Unterminated`
/// when a function-like macro is followed by `(` with no matching `)` in `tokens`.
pub fn try_expand_at(
    tokens: &mut Vec<PPToken>,
    i: usize,
    macros: &Macros,
    loc: &dyn ExpansionLoc,
) -> Result<ExpandOutcome> {
    let mut trailing_ws = false;
    try_expand_at_inner(tokens, &mut trailing_ws, i, macros, loc)
}

fn try_expand_at_inner(
    tokens: &mut Vec<PPToken>,
    trailing_ws: &mut bool,
    i: usize,
    macros: &Macros,
    loc: &dyn ExpansionLoc,
) -> Result<ExpandOutcome> {
    let Some(name_tok) = tokens.get(i) else {
        return Ok(ExpandOutcome::Skipped);
    };
    if name_tok.kind != PPKind::Ident || name_tok.hs.hides(&name_tok.text) {
        return Ok(ExpandOutcome::Skipped);
    }
    let Some(def) = macros.get(&name_tok.text) else {
        return Ok(ExpandOutcome::Skipped);
    };
    let leading_ws = name_tok.ws;
    let call_span = name_tok.span.clone();

    let (consumed, hs, mut produced) = match &def.0 {
        MacroBody::Predefined(pre) => {
            let (kind, text) = match pre {
                Predefined::Fixed { kind, text } => (*kind, text.clone()),
                Predefined::Line => (PPKind::PPNumber, loc.line(&call_span).to_string()),
                Predefined::File => (PPKind::StrLit, loc.file().to_owned()),
            };
            let hs = name_tok.hs.with(&name_tok.text);
            let tok = PPToken {
                text,
                kind,
                nl: false,
                ws: false,
                span: call_span,
                hs: HideSet::default(),
            };
            (1, hs, TokenSeq::single(tok))
        }
        MacroBody::User { kind: UserKind::Object(body), .. } => {
            let hs = name_tok.hs.with(&name_tok.text);
            let produced = eval_items(body, &call_span, &mut |t, _| {
                let mut tok = t.clone();
                tok.span = call_span.clone();
                Ok(TokenSeq::single(tok))
            })?;
            (1, hs, produced)
        }
        MacroBody::User { kind: UserKind::Fixed { params, body }, .. } => {
            let (inner_len, rparen_hs) = match find_invocation_parens(tokens, i) {
                Invocation::NotACall => return Ok(ExpandOutcome::Skipped),
                Invocation::Unterminated => return Ok(ExpandOutcome::Unterminated),
                Invocation::Complete { inner_len, rparen_hs } => (inner_len, rparen_hs),
            };
            let hs = name_tok.hs.intersect(&rparen_hs).with(&name_tok.text);
            let inner = tokens
                .get(i + 2..i + 2 + inner_len)
                .expect("bounds verified by find_invocation_parens");
            let mut args = collect_fixed_args(inner, params.len(), name_tok)?;
            let produced = eval_items(body, &call_span, &mut |a, mode| {
                eval_base_atom(a, mode, &mut args, macros, loc, &call_span)
            })?;
            (inner_len + 3, hs, produced)
        }
        MacroBody::User { kind: UserKind::Variadic { fixed_params, body }, .. } => {
            let (inner_len, rparen_hs) = match find_invocation_parens(tokens, i) {
                Invocation::NotACall => return Ok(ExpandOutcome::Skipped),
                Invocation::Unterminated => return Ok(ExpandOutcome::Unterminated),
                Invocation::Complete { inner_len, rparen_hs } => (inner_len, rparen_hs),
            };
            let hs = name_tok.hs.intersect(&rparen_hs).with(&name_tok.text);
            let inner = tokens
                .get(i + 2..i + 2 + inner_len)
                .expect("bounds verified by find_invocation_parens");
            let mut args = collect_var_args(inner, fixed_params.len(), name_tok)?;
            let produced = eval_items(body, &call_span, &mut |a, mode| {
                eval_var_atom(a, mode, &mut args, macros, loc, &call_span)
            })?;
            (inner_len + 3, hs, produced)
        }
    };

    // 6.10.5.4: paint every produced token with the invocation hide set, and
    // clear `nl` so macro output can never be mistaken for a directive start.
    for token in &mut produced.tokens {
        token.nl = false;
        token.hs = token.hs.union(&hs);
    }

    splice_expansion(tokens, trailing_ws, i, consumed, leading_ws, produced);
    Ok(ExpandOutcome::Expanded)
}

enum Invocation {
    NotACall,
    Complete { inner_len: usize, rparen_hs: HideSet },
    Unterminated,
}

/// Inspect the tokens after a function-like macro name at `tokens[i]`: distinguish
/// a bare name (no `(`), a balanced `( ... )`, and an unterminated `( ...`.
fn find_invocation_parens(tokens: &[PPToken], i: usize) -> Invocation {
    let Some(lparen) = tokens.get(i + 1) else {
        return Invocation::NotACall;
    };
    if !lparen.is_punct(Punct::LParen) {
        return Invocation::NotACall;
    }
    let Some(after_lparen) = tokens.get(i + 2..) else {
        return Invocation::Unterminated;
    };
    let mut depth: usize = 1;
    for (idx, tok) in after_lparen.iter().enumerate() {
        if tok.is_punct(Punct::LParen) {
            depth += 1;
        } else if tok.is_punct(Punct::RParen) {
            depth -= 1;
            if depth == 0 {
                return Invocation::Complete { inner_len: idx, rparen_hs: tok.hs.clone() };
            }
        }
    }
    Invocation::Unterminated
}

#[cfg(test)]
mod tests {
    use super::{super::tests::*, *};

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
        let mut tokens = tokenize(src);
        expand(&mut tokens, macros, &DummyLoc).unwrap();
        let texts: Vec<_> = tokens.iter().map(|t| t.text.as_str()).collect();
        texts.join(" ")
    }

    fn try_expand_str(src: &str, macros: &Macros) -> Result<String> {
        let mut tokens = tokenize(src);
        expand(&mut tokens, macros, &DummyLoc)?;
        let texts: Vec<_> = tokens.iter().map(|t| t.text.as_str()).collect();
        Ok(texts.join(" "))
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

        // Verify stringized tokens promote cleanly to phase-6 StrLit bytes.
        let mut toks = tokenize(r#"S("a\nb") S('\'') S(  x   y  )"#);
        expand(&mut toks, &m, &DummyLoc).unwrap();
        let promoted = super::super::promote_all(toks).unwrap();
        assert_eq!(promoted.len(), 1);
        assert!(matches!(
            &promoted[0].kind,
            super::super::TokenKind::StrLit { value, .. } if value == br#""a\nb"'\''x y"#
        ));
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
        // identical definitions succeed
        assert!(parse_def("define A 1\ndefine A   1").is_ok());
        assert!(parse_def("define F(a,b) a + b\ndefine F( a , b )   a + b").is_ok());
        assert!(parse_def("define EMPTY\ndefine EMPTY").is_ok());

        // differing definitions fail
        for bad in [
            "define A 1\ndefine A 2",
            "define A 1+2\ndefine A 1 + 2",
            "define A 1\ndefine A() 1",
            "define F(a) a\ndefine F(b) b",
            "define F(a) a\ndefine F(a, ...) a",
            "define F(a) #a\ndefine F(a) %:a",
        ] {
            assert!(parse_def(bad).is_err(), "`{bad}` should be rejected");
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
}
