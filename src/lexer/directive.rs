use std::collections::HashMap;

use anyhow::Result;

use super::{COMMA, HideSet, LPAREN, PPKind, PPToken, RPAREN, VA_ARGS, VA_OPT, dfa};
use crate::diagnostic::Span;

const DEFINED: &str = "defined";
const ELLIPSIS: &str = "...";

/// The macro table, keyed by macro name. Threaded through preprocessing so
/// definitions from an included file apply to its includer.
pub type Macros = HashMap<String, MacroDef>;

/// Validated macro definition (6.10.5). Every definition-time constraint
/// (6.10.5, 6.10.5.1, 6.10.5.2, 6.10.5.3) is enforced during construction so
/// expansion is a total function over a well-formed definition and checked
/// arguments.
#[derive(Debug)]
pub struct MacroDef {
    kind: MacroKind,
    identity: Vec<IdentityToken>,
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
enum MacroKind {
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

/// One replacement-list unit: either a standalone atom or a `##` paste chain
/// of at least two atoms. Leading, trailing, and consecutive `##` (6.10.5.3p1)
/// are unrepresentable.
#[derive(Debug)]
enum Item<A> {
    Single(A),
    Paste(PasteChain<A>),
}

/// Two or more atoms joined by `##`, carrying each operator's span and whether
/// white space preceded the chain in the replacement list.
#[derive(Debug)]
struct PasteChain<A> {
    ws: bool,
    first: A,
    second: (Span, A),
    rest: Vec<(Span, A)>,
}

/// Function-like replacement atom without `__VA_OPT__`, parameterized by the
/// legal parameter reference type (`ParamIdx` in fixed macros, `VaParam` in
/// variadic macros and `__VA_OPT__` bodies).
#[derive(Debug)]
enum BaseAtom<P> {
    Literal(PPToken),
    Param { param: P, ws: bool },
    Stringize { param: P, ws: bool, span: Span },
}

/// Top-level atom of a variadic function-like macro. `__VA_OPT__` holds
/// `Item<BaseAtom<VaParam>>`, making nested `__VA_OPT__` (6.10.5.1p3)
/// unrepresentable.
#[derive(Debug)]
enum VarAtom {
    Base(BaseAtom<VaParam>),
    VaOpt(Vec<Item<BaseAtom<VaParam>>>),
    StringizeVaOpt { body: Vec<Item<BaseAtom<VaParam>>>, ws: bool, span: Span },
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
            if is_punct(tok, LPAREN) {
                depth += 1;
            } else if is_punct(tok, RPAREN) {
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

fn is_punct(tok: &PPToken, s: &str) -> bool {
    tok.kind == PPKind::Punct && tok.text == s
}

/// 6.4.6p3: `%:` behaves as `#` except for spelling.
fn is_hash(tok: &PPToken) -> bool {
    tok.kind == PPKind::Punct && matches!(tok.text.as_str(), "#" | "%:")
}

/// 6.4.6p3: `%:%:` behaves as `##` except for spelling.
fn is_hash_hash(tok: &PPToken) -> bool {
    tok.kind == PPKind::Punct && matches!(tok.text.as_str(), "##" | "%:%:")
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
    if let Some(extra) = cur.next() {
        return Err(extra.err("extra tokens after `#undef`").into());
    }
    macros.remove(&name_tok.text);
    Ok(())
}

impl MacroDef {
    /// Parse and validate everything after the macro name on a `#define` line.
    pub fn parse(rest: &[PPToken]) -> Result<Self> {
        let mut cur = Cursor::new(rest);
        // 6.10.5: an immediately-adjacent `(` opens a function-like macro.
        if let Some(lparen) = cur.next_if(|t| is_punct(t, LPAREN) && !t.ws) {
            let (params, variadic) = parse_param_list(&mut cur, lparen)?;
            let body_tokens = cur.rest();
            let identity = build_identity(body_tokens);
            let kind = if variadic {
                let body = parse_var_body(body_tokens, &params)?;
                MacroKind::Variadic { fixed_params: params, body }
            } else {
                let body = parse_fixed_body(body_tokens, &params)?;
                MacroKind::Fixed { params, body }
            };
            return Ok(Self { kind, identity });
        }

        let Some(first) = cur.peek() else {
            return Ok(Self { kind: MacroKind::Object(Vec::new()), identity: Vec::new() });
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
        Ok(Self { kind: MacroKind::Object(body), identity })
    }

    /// 6.10.5p2: identical kind, parameter count/spellings, and replacement list.
    pub fn is_identical_to(&self, other: &Self) -> bool {
        if self.identity != other.identity {
            return false;
        }
        match (&self.kind, &other.kind) {
            (MacroKind::Object(_), MacroKind::Object(_)) => true,
            (MacroKind::Fixed { params: a, .. }, MacroKind::Fixed { params: b, .. }) => a == b,
            (
                MacroKind::Variadic { fixed_params: a, .. },
                MacroKind::Variadic { fixed_params: b, .. },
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
        Some(tok) if is_punct(tok, RPAREN) => {
            cur.next();
            return Ok((params, false));
        }
        Some(tok) if is_punct(tok, ELLIPSIS) => {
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
        if is_punct(sep, RPAREN) {
            return Ok((params, false));
        }
        if !is_punct(sep, COMMA) {
            return Err(sep
                .err("expected `,` or `)` in macro parameter list")
                .into());
        }
        // After `,`, expect either `...` followed by `)` or another parameter.
        if let Some(dots) = cur.next_if(|t| is_punct(t, ELLIPSIS)) {
            expect_param_rparen(cur, dots)?;
            return Ok((params, true));
        }
    }
}

fn expect_param_rparen(cur: &mut Cursor<'_>, dots: &PPToken) -> Result<()> {
    match cur.next() {
        Some(tok) if is_punct(tok, RPAREN) => Ok(()),
        Some(tok) => Err(tok
            .err("expected `)` after `...` in macro parameter list")
            .into()),
        None => Err(dots.err("unterminated macro parameter list").into()),
    }
}

/// Parse a sequence of `Item<A>`, enforcing 6.10.5.3p1 (no leading, trailing,
/// or consecutive `##`) in one place for every replacement-list context.
fn parse_items<A>(
    tokens: &[PPToken],
    context: &str,
    mut parse_atom: impl FnMut(&PPToken, &mut Cursor<'_>, bool) -> Result<A>,
) -> Result<Vec<Item<A>>> {
    let mut cur = Cursor::new(tokens);
    let mut items = Vec::new();
    let mut is_first = true;

    while let Some(tok) = cur.next() {
        if is_hash_hash(tok) {
            return Err(tok
                .err(format!("`##` cannot appear at either end of {context}"))
                .into());
        }
        let chain_ws = !is_first && tok.ws;
        let first = parse_atom(tok, &mut cur, is_first)?;
        is_first = false;

        if let Some(first_op) = cur.next_if(is_hash_hash) {
            let second_atom = parse_paste_rhs(&mut cur, first_op, context, &mut parse_atom)?;
            let mut rest = Vec::new();
            while let Some(next_op) = cur.next_if(is_hash_hash) {
                let atom = parse_paste_rhs(&mut cur, next_op, context, &mut parse_atom)?;
                rest.push((next_op.span.clone(), atom));
            }
            items.push(Item::Paste(PasteChain {
                ws: chain_ws,
                first,
                second: (first_op.span.clone(), second_atom),
                rest,
            }));
        } else {
            items.push(Item::Single(first));
        }
    }
    Ok(items)
}

fn parse_paste_rhs<A>(
    cur: &mut Cursor<'_>,
    op: &PPToken,
    context: &str,
    parse_atom: &mut impl FnMut(&PPToken, &mut Cursor<'_>, bool) -> Result<A>,
) -> Result<A> {
    match cur.next() {
        None => Err(op
            .err(format!("`##` cannot appear at either end of {context}"))
            .into()),
        Some(tok) if is_hash_hash(tok) => Err(tok.err("unexpected `##` after `##`").into()),
        // Whitespace after `##` separates the operator from its operand, not output tokens.
        Some(tok) => parse_atom(tok, cur, true),
    }
}

fn parse_object_body(tokens: &[PPToken]) -> Result<Vec<Item<PPToken>>> {
    parse_items(tokens, "a replacement list", |tok, _, _| {
        reject_variadic_idents(tok)?;
        Ok(tok.clone())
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
    parse_items(tokens, "a replacement list", |tok, cur, is_first| {
        parse_base_atom(tok, cur, is_first, |t| {
            reject_variadic_idents(t)?;
            Ok(find_fixed_param(params, t))
        })
    })
}

fn parse_var_body(tokens: &[PPToken], fixed_params: &[String]) -> Result<Vec<Item<VarAtom>>> {
    parse_items(tokens, "a replacement list", |tok, cur, is_first| {
        // 6.10.5.2p1: `#` may stringize a parameter, `__VA_ARGS__`, or `__VA_OPT__(...)`.
        if is_hash(tok) {
            let ws = !is_first && tok.ws;
            let Some(target) = cur.next() else {
                return Err(tok.err("`#` must be followed by a macro parameter").into());
            };
            if target.kind == PPKind::Ident && target.text == VA_OPT {
                let body = parse_va_opt_body(cur, target, fixed_params)?;
                return Ok(VarAtom::StringizeVaOpt { body, ws, span: tok.span.clone() });
            }
            let Some(param) = resolve_var_param(fixed_params, target) else {
                return Err(target
                    .err("`#` must be followed by a macro parameter")
                    .into());
            };
            return Ok(VarAtom::Base(BaseAtom::Stringize {
                param,
                ws,
                span: tok.span.clone(),
            }));
        }
        if tok.kind == PPKind::Ident && tok.text == VA_OPT {
            let body = parse_va_opt_body(cur, tok, fixed_params)?;
            return Ok(VarAtom::VaOpt(body));
        }
        let atom = parse_base_atom(tok, cur, is_first, |t| {
            Ok(resolve_var_param(fixed_params, t))
        })?;
        Ok(VarAtom::Base(atom))
    })
}

fn parse_va_opt_body(
    cur: &mut Cursor<'_>,
    va_opt: &PPToken,
    fixed_params: &[String],
) -> Result<Vec<Item<BaseAtom<VaParam>>>> {
    let lparen = match cur.next() {
        Some(tok) if is_punct(tok, LPAREN) => tok,
        Some(tok) => return Err(tok.err("`__VA_OPT__` must be followed by `(`").into()),
        None => return Err(va_opt.err("`__VA_OPT__` must be followed by `(`").into()),
    };
    let inner = cur.take_balanced(lparen, "unterminated `__VA_OPT__`")?;
    parse_items(inner, "`__VA_OPT__`", |tok, inner_cur, is_first| {
        parse_base_atom(tok, inner_cur, is_first, |t| {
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
    is_first: bool,
    mut resolve_param: impl FnMut(&PPToken) -> Result<Option<P>>,
) -> Result<BaseAtom<P>> {
    if is_hash(tok) {
        let Some(target) = cur.next() else {
            return Err(tok.err("`#` must be followed by a macro parameter").into());
        };
        let Some(param) = resolve_param(target)? else {
            return Err(target
                .err("`#` must be followed by a macro parameter")
                .into());
        };
        return Ok(BaseAtom::Stringize { param, ws: !is_first && tok.ws, span: tok.span.clone() });
    }
    if let Some(param) = resolve_param(tok)? {
        return Ok(BaseAtom::Param { param, ws: !is_first && tok.ws });
    }
    Ok(BaseAtom::Literal(tok.clone()))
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

/// One invocation argument, lazily prescanned on first normal-substitution use
/// so unused, stringized, and pasted arguments are never prescanned (6.10.5.1p1).
struct ArgSlot {
    raw: Vec<PPToken>,
    expanded: Option<Vec<PPToken>>,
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

    fn expanded(&mut self, macros: &Macros) -> Result<&[PPToken]> {
        if let Some(ref toks) = self.expanded {
            return Ok(toks);
        }
        let mut copy = self.raw.clone();
        expand(&mut copy, macros)?;
        Ok(self.expanded.insert(copy))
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
        if is_punct(tok, LPAREN) {
            depth += 1;
            cur.push(tok.clone());
        } else if is_punct(tok, RPAREN) {
            depth = depth.saturating_sub(1);
            cur.push(tok.clone());
        } else if depth == 0 && is_punct(tok, COMMA) {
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
        if is_punct(tok, LPAREN) {
            depth += 1;
            cur.push(tok.clone());
        } else if is_punct(tok, RPAREN) {
            depth = depth.saturating_sub(1);
            cur.push(tok.clone());
        } else if depth == 0 && is_punct(tok, COMMA) {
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
/// `PasteChain` and handling placemarkers (empty token lists).
fn eval_items<A>(
    items: &[Item<A>],
    eval_atom: &mut impl FnMut(&A, EvalMode) -> Result<Vec<PPToken>>,
) -> Result<Vec<PPToken>> {
    let mut out = Vec::new();
    for item in items {
        match item {
            Item::Single(atom) => out.extend(eval_atom(atom, EvalMode::Normal)?),
            Item::Paste(chain) => {
                let mut acc = eval_atom(&chain.first, EvalMode::Paste)?;
                let first_empty = acc.is_empty();
                for (op_span, rhs_atom) in std::iter::once(&chain.second).chain(&chain.rest) {
                    let rhs = eval_atom(rhs_atom, EvalMode::Paste)?;
                    acc = paste_sequences(acc, op_span, rhs)?;
                }
                if first_empty && let Some(first) = acc.first_mut() {
                    first.ws = chain.ws;
                }
                out.extend(acc);
            }
        }
    }
    Ok(out)
}

fn eval_base_atom<P: Copy>(
    atom: &BaseAtom<P>,
    mode: EvalMode,
    args: &mut impl ArgLookup<P>,
    macros: &Macros,
) -> Result<Vec<PPToken>> {
    match atom {
        BaseAtom::Literal(tok) => Ok(vec![tok.clone()]),
        BaseAtom::Param { param, ws } => {
            let mut toks = match mode {
                EvalMode::Paste => args.slot(*param).raw().to_vec(),
                EvalMode::Normal => args.slot(*param).expanded(macros)?.to_vec(),
            };
            if let Some(first) = toks.first_mut() {
                first.ws |= *ws;
            }
            Ok(toks)
        }
        BaseAtom::Stringize { param, ws, span } => {
            let raw = args.slot(*param).raw();
            Ok(vec![stringize_tokens(raw, *ws, span)?])
        }
    }
}

fn eval_var_atom(
    atom: &VarAtom,
    mode: EvalMode,
    args: &mut VarArgs,
    macros: &Macros,
) -> Result<Vec<PPToken>> {
    match atom {
        VarAtom::Base(base) => eval_base_atom(base, mode, args, macros),
        VarAtom::VaOpt(body) => eval_va_opt(body, args, macros),
        VarAtom::StringizeVaOpt { body, ws, span } => {
            let toks = eval_va_opt(body, args, macros)?;
            Ok(vec![stringize_tokens(&toks, *ws, span)?])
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
) -> Result<Vec<PPToken>> {
    if args.va.expanded(macros)?.is_empty() {
        return Ok(Vec::new());
    }
    eval_items(body, &mut |a, mode| eval_base_atom(a, mode, args, macros))
}

/// 6.10.5.2p2: turn a token sequence into a string literal preprocessing token.
fn stringize_tokens(tokens: &[PPToken], ws: bool, span: &Span) -> Result<PPToken> {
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
        return Err(span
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
        ws,
        span: span.clone(),
        hs: HideSet::default(),
    })
}

/// 6.10.5.3p3: concatenate the last token of `lhs` with the first token of
/// `rhs`. Either empty side acts as a placemarker identity element.
fn paste_sequences(
    mut lhs: Vec<PPToken>,
    op_span: &Span,
    rhs: Vec<PPToken>,
) -> Result<Vec<PPToken>> {
    let Some(left) = lhs.pop() else {
        return Ok(rhs);
    };
    let mut rhs_iter = rhs.into_iter();
    let Some(right) = rhs_iter.next() else {
        lhs.push(left);
        return Ok(lhs);
    };

    let pasted = paste_pair(&left, &right, op_span)?;
    lhs.push(pasted);
    lhs.extend(rhs_iter);
    Ok(lhs)
}

/// Re-lex `left.text + right.text` and require it to form exactly one valid
/// preprocessing token (6.10.5.3p3).
fn paste_pair(left: &PPToken, right: &PPToken, op_span: &Span) -> Result<PPToken> {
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

    Ok(PPToken {
        text: combined,
        kind,
        nl: false,
        ws: left.ws,
        span: op_span.clone(),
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

/// Rescan `tokens` until no expandable macro invocation remains. Terminates
/// because every expansion paints its output: hide sets only grow.
pub fn expand(tokens: &mut Vec<PPToken>, macros: &Macros) -> Result<()> {
    let mut i = 0;
    while i < tokens.len() {
        if !try_expand_at(tokens, i, macros)? {
            i += 1;
        }
    }
    Ok(())
}

/// Expand the macro invocation starting at `tokens[i]`, if there is one.
/// Returns whether an expansion happened — the caller should rescan from `i`
/// (not advance) when it did.
pub fn try_expand_at(tokens: &mut Vec<PPToken>, i: usize, macros: &Macros) -> Result<bool> {
    let Some(name_tok) = tokens.get(i) else {
        return Ok(false);
    };
    if name_tok.kind != PPKind::Ident || name_tok.hs.hides(&name_tok.text) {
        return Ok(false);
    }
    let Some(def) = macros.get(&name_tok.text) else {
        return Ok(false);
    };

    let (consumed, hs, mut produced) = match &def.kind {
        MacroKind::Object(body) => {
            let hs = name_tok.hs.with(&name_tok.text);
            let produced = eval_items(body, &mut |t, _| Ok(vec![t.clone()]))?;
            (1, hs, produced)
        }
        MacroKind::Fixed { params, body } => {
            let Some((inner_len, rparen_hs)) = find_invocation_parens(tokens, i) else {
                return Ok(false);
            };
            let hs = name_tok.hs.intersect(&rparen_hs).with(&name_tok.text);
            let inner = tokens
                .get(i + 2..i + 2 + inner_len)
                .expect("bounds verified by find_invocation_parens");
            let mut args = collect_fixed_args(inner, params.len(), name_tok)?;
            let produced = eval_items(body, &mut |a, mode| {
                eval_base_atom(a, mode, &mut args, macros)
            })?;
            (inner_len + 3, hs, produced)
        }
        MacroKind::Variadic { fixed_params, body } => {
            let Some((inner_len, rparen_hs)) = find_invocation_parens(tokens, i) else {
                return Ok(false);
            };
            let hs = name_tok.hs.intersect(&rparen_hs).with(&name_tok.text);
            let inner = tokens
                .get(i + 2..i + 2 + inner_len)
                .expect("bounds verified by find_invocation_parens");
            let mut args = collect_var_args(inner, fixed_params.len(), name_tok)?;
            let produced = eval_items(body, &mut |a, mode| {
                eval_var_atom(a, mode, &mut args, macros)
            })?;
            (inner_len + 3, hs, produced)
        }
    };

    // 6.10.5.4: paint every produced token with the invocation hide set, and
    // clear `nl` so macro output can never be mistaken for a directive start.
    for token in &mut produced {
        token.nl = false;
        token.hs = token.hs.union(&hs);
    }

    tokens.splice(i..i + consumed, produced);
    Ok(true)
}

/// If `tokens[i + 1]` is `(` and has a matching `)` in `tokens`, return the
/// number of tokens strictly between `(` and `)` and the `)`'s hide set.
fn find_invocation_parens(tokens: &[PPToken], i: usize) -> Option<(usize, HideSet)> {
    let lparen = tokens.get(i + 1)?;
    if !is_punct(lparen, LPAREN) {
        return None;
    }
    let after_lparen = tokens.get(i + 2..)?;
    let mut depth: usize = 1;
    for (idx, tok) in after_lparen.iter().enumerate() {
        if is_punct(tok, LPAREN) {
            depth += 1;
        } else if is_punct(tok, RPAREN) {
            depth -= 1;
            if depth == 0 {
                return Some((idx, tok.hs.clone()));
            }
        }
    }
    None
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

    fn expand_str(src: &str, macros: &Macros) -> String {
        let mut tokens = tokenize(src);
        expand(&mut tokens, macros).unwrap();
        let texts: Vec<_> = tokens.iter().map(|t| t.text.as_str()).collect();
        texts.join(" ")
    }

    fn try_expand_str(src: &str, macros: &Macros) -> Result<String> {
        let mut tokens = tokenize(src);
        expand(&mut tokens, macros)?;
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
        expand(&mut toks, &m).unwrap();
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
}
