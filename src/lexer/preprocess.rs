//! Translation phase 4: the preprocessing driver. Owns the macro table and
//! runs directives + macro expansion over the pp-token stream. The phase 1–3
//! text handling and the tokenizer itself live in `lexer.rs`; the macro
//! machinery (definitions, hide sets, expansion) in `directive.rs`.

use std::{
    collections::HashMap,
    fs,
    io::Read,
    path::{Path, PathBuf},
};

use anyhow::{Result, anyhow};

use super::{
    HideSet, LogicalSource, PPKind, PPToken, TokenKind, TokenizedSource, directive, is_hash,
};
use crate::diagnostic::{SourceId, SourceManager, Span};

const MAX_INCLUDE_DEPTH: usize = 200;
const MAX_IF_EXPR_DEPTH: usize = 256;

// N3220 6.10.10.2. This compiler supplies a freestanding environment.
// String-valued __DATE__ and __TIME__ remain unsupported.
const PREDEFINED_NUMBERS: &[(&str, &str)] = &[
    ("__STDC__", "1"),
    ("__STDC_VERSION__", "202311L"),
    ("__STDC_HOSTED__", "0"),
    ("__STDC_EMBED_NOT_FOUND__", "0"),
    ("__STDC_EMBED_FOUND__", "1"),
    ("__STDC_EMBED_EMPTY__", "2"),
    ("__STDC_UTF_16__", "1"),
    ("__STDC_UTF_32__", "1"),
];

// N3220 6.10.10.1p2: predefined macro names shall not be defined or undefined.
fn is_predefined_macro(name: &str) -> bool {
    matches!(name, "__LINE__" | "__FILE__")
        || PREDEFINED_NUMBERS.iter().any(|&(pre, _)| pre == name)
}

fn reject_predefined_target(rest: &[PPToken]) -> Result<()> {
    if let Some(target) = rest.first()
        && is_predefined_macro(&target.text)
    {
        return Err(target
            .err("predefined macro cannot be defined or undefined")
            .into());
    }
    Ok(())
}

fn format_diagnostic(name: &PPToken, rest: &[PPToken]) -> String {
    format!(
        "#{} {}",
        name.text,
        rest.iter()
            .map(|t| t.text.as_str())
            .collect::<Vec<_>>()
            .join(" ")
    )
}

fn quote_file_name(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let mut out = String::with_capacity(raw.len() + 2);
    out.push('"');
    for ch in raw.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            _ => out.push(ch),
        }
    }
    out.push('"');
    out
}

// N3220 6.10p1: a preprocessing file is a sequence of directive lines and text
// lines. Because classification happens on phase-3 lines before macro
// expansion, a `#` produced by expansion can never be treated as a directive
// (6.10.5.5p3).
enum Line<'t> {
    Directive { tokens: &'t [PPToken], eol_phys: usize },
    Text(&'t [PPToken]),
}

struct LineCursor<'t> {
    source: &'t TokenizedSource,
    next_idx: usize,
}

impl<'t> LineCursor<'t> {
    fn new(source: &'t TokenizedSource) -> Self {
        Self { source, next_idx: 0 }
    }

    fn peek(&self) -> Option<Line<'t>> {
        let logical = self.source.line(self.next_idx)?;
        let (first, tail) = logical
            .tokens
            .split_first()
            .expect("TokenizedSource only records non-empty logical lines");
        Some(if is_hash(first) {
            Line::Directive { tokens: tail, eol_phys: logical.eol_phys }
        } else {
            Line::Text(logical.tokens)
        })
    }

    fn next(&mut self) -> Option<Line<'t>> {
        let line = self.peek()?;
        self.next_idx += 1;
        Some(line)
    }

    // Pull the next line only if it is a text line, preventing function-like
    // macro invocations from crossing a directive.
    fn next_text(&mut self) -> Option<&'t [PPToken]> {
        let Line::Text(tokens) = self.peek()? else {
            return None;
        };
        self.next_idx += 1;
        Some(tokens)
    }
}

#[derive(Clone, Copy)]
enum Condition {
    Expression,
    Defined,
    NotDefined,
}

#[derive(Clone, Copy)]
enum Conditional {
    If(Condition),
    Elif(Condition),
    Else,
    Endif,
}

enum Directive<'t> {
    Conditional { kind: Conditional, name: &'t PPToken, rest: &'t [PPToken] },
    Define { name: &'t PPToken, rest: &'t [PPToken] },
    Undef { name: &'t PPToken, rest: &'t [PPToken] },
    Include { name: &'t PPToken, rest: &'t [PPToken] },
    Embed { name: &'t PPToken, rest: &'t [PPToken] },
    Line { name: &'t PPToken, rest: &'t [PPToken], eol_phys: usize },
    Error { name: &'t PPToken, rest: &'t [PPToken] },
    Warning { name: &'t PPToken, rest: &'t [PPToken] },
    Pragma { name: &'t PPToken, rest: &'t [PPToken] },
    Null,
    Unknown(&'t PPToken),
}

impl<'t> Directive<'t> {
    fn parse(tokens: &'t [PPToken], eol_phys: usize) -> Self {
        let Some((name, rest)) = tokens.split_first() else {
            return Self::Null;
        };
        if name.kind != PPKind::Ident {
            return Self::Unknown(name);
        }
        match name.text.as_str() {
            "if" => Self::Conditional { kind: Conditional::If(Condition::Expression), name, rest },
            "ifdef" => Self::Conditional { kind: Conditional::If(Condition::Defined), name, rest },
            "ifndef" => {
                Self::Conditional { kind: Conditional::If(Condition::NotDefined), name, rest }
            }
            "elif" => {
                Self::Conditional { kind: Conditional::Elif(Condition::Expression), name, rest }
            }
            "elifdef" => {
                Self::Conditional { kind: Conditional::Elif(Condition::Defined), name, rest }
            }
            "elifndef" => {
                Self::Conditional { kind: Conditional::Elif(Condition::NotDefined), name, rest }
            }
            "else" => Self::Conditional { kind: Conditional::Else, name, rest },
            "endif" => Self::Conditional { kind: Conditional::Endif, name, rest },
            "define" => Self::Define { name, rest },
            "undef" => Self::Undef { name, rest },
            "include" => Self::Include { name, rest },
            "embed" => Self::Embed { name, rest },
            "line" => Self::Line { name, rest, eol_phys },
            "error" => Self::Error { name, rest },
            "warning" => Self::Warning { name, rest },
            "pragma" => Self::Pragma { name, rest },
            _ => Self::Unknown(name),
        }
    }
}

// N3220 6.10.2: an active branch has necessarily been taken; an enclosing
// skipped group cannot acquire an active branch. Else closes branch selection.
#[derive(Clone, Copy)]
enum Branch {
    Suppressed,
    Seeking,
    Active,
    Taken,
    Else(bool),
}

impl Branch {
    fn active(self) -> bool {
        matches!(self, Self::Active | Self::Else(true))
    }
}

struct Cond {
    branch: Branch,
    span: Span,
}

// Per-file conditional nesting state (N3220 6.10.2): groups must balance
// within the source file that opened them.
struct CondStack(Vec<Cond>);

impl CondStack {
    fn new() -> Self {
        Self(Vec::new())
    }

    fn is_active(&self) -> bool {
        self.0.last().is_none_or(|c| c.branch.active())
    }

    fn enclosing_active(&self) -> bool {
        self.0.iter().rev().nth(1).is_none_or(|c| c.branch.active())
    }

    fn step(
        &mut self,
        kind: Conditional,
        name: &PPToken,
        rest: &[PPToken],
        eval: impl FnOnce(Condition) -> Result<bool>,
    ) -> Result<()> {
        let enclosing_active = self.enclosing_active();
        match kind {
            Conditional::If(condition) => {
                let branch = if !self.is_active() {
                    Branch::Suppressed
                } else if eval(condition)? {
                    Branch::Active
                } else {
                    Branch::Seeking
                };
                self.0.push(Cond { branch, span: name.span.clone() });
            }
            Conditional::Elif(condition) => {
                let Some(c) = self.0.last_mut() else {
                    return Err(name.err(format!("`#{}` without `#if`", name.text)).into());
                };
                c.branch = match c.branch {
                    Branch::Else(_) => {
                        return Err(name.err(format!("`#{}` after `#else`", name.text)).into());
                    }
                    Branch::Seeking => {
                        if eval(condition)? {
                            Branch::Active
                        } else {
                            Branch::Seeking
                        }
                    }
                    Branch::Active | Branch::Taken => Branch::Taken,
                    Branch::Suppressed => Branch::Suppressed,
                };
            }
            Conditional::Else => {
                let Some(c) = self.0.last_mut() else {
                    return Err(name.err("`#else` without `#if`").into());
                };
                if matches!(c.branch, Branch::Else(_)) {
                    return Err(name.err("duplicate `#else`").into());
                }
                if enclosing_active && let Some(extra) = rest.first() {
                    return Err(extra.err("extra tokens after `#else`").into());
                }
                c.branch = Branch::Else(matches!(c.branch, Branch::Seeking));
            }
            Conditional::Endif => {
                if self.0.pop().is_none() {
                    return Err(name.err("`#endif` without `#if`").into());
                }
                if enclosing_active && let Some(extra) = rest.first() {
                    return Err(extra.err("extra tokens after `#endif`").into());
                }
            }
        }
        Ok(())
    }

    fn finish(self) -> Result<()> {
        if let Some(c) = self.0.last() {
            return Err(c
                .span
                .clone()
                .into_error(anyhow!("unterminated conditional directive"))
                .into());
        }
        Ok(())
    }
}

// Per-file presumed line and file name for `#line`, `__LINE__`, and `__FILE__`
// (N3220 6.10.6, 6.10.10.1). Physical locations stay owned by `SourceManager`.
struct PresumedLocation {
    src: SourceId,
    line_offset: i64,
    file: String,
}

impl PresumedLocation {
    fn for_source(sm: &SourceManager, src: SourceId) -> Self {
        Self { src, line_offset: 0, file: quote_file_name(sm.path(src)) }
    }

    fn line(&self, sm: &SourceManager, span: &Span) -> u64 {
        let phys = sm.line_of_start(span) as i64;
        u64::try_from(phys + self.line_offset).unwrap_or(1)
    }

    fn apply_line(
        &mut self,
        sm: &SourceManager,
        eol_phys: usize,
        new_line: u32,
        new_file: Option<String>,
    ) {
        let next_phys = sm.line_of_offset(self.src, eol_phys) as i64 + 1;
        self.line_offset = new_line as i64 - next_phys;
        if let Some(file) = new_file {
            self.file = file;
        }
    }
}

/// Pull following text lines into `buf` only as far as needed to see whether
/// `buf[0]` is a function-like macro invocation and to balance its `(...)`.
fn fill_invocation(buf: &mut Vec<PPToken>, lines: &mut LineCursor<'_>) {
    if buf.len() == 1
        && let Some(more) = lines.next_text()
    {
        buf.extend_from_slice(more);
    }
    let Some(lparen) = buf.get(1) else {
        return;
    };
    if !(lparen.kind == PPKind::Punct && lparen.text == "(") {
        return;
    }
    let mut depth: usize = 0;
    let mut scan = 1;
    loop {
        while let Some(tok) = buf.get(scan) {
            scan += 1;
            if tok.kind == PPKind::Punct {
                if tok.text == "(" {
                    depth += 1;
                } else if tok.text == ")" {
                    depth -= 1;
                    if depth == 0 {
                        return;
                    }
                }
            }
        }
        let Some(more) = lines.next_text() else {
            return;
        };
        buf.extend_from_slice(more);
    }
}

pub struct Preprocessor<'a> {
    sm: &'a SourceManager,
    // N3220 6.10.3: included definitions remain visible in the includer.
    macros: directive::Macros,
    loaded: HashMap<PathBuf, SourceId>,
}

impl<'a> Preprocessor<'a> {
    pub fn new(sm: &'a SourceManager) -> Self {
        Self {
            sm,
            macros: directive::Macros::default(),
            loaded: HashMap::new(),
        }
    }

    /// Preprocess `path` and everything it includes into one pp-token stream.
    /// The span is the root file's end, for diagnostics at end of input.
    pub fn process(mut self, path: impl AsRef<Path>) -> Result<(Vec<PPToken>, Span)> {
        let path = fs::canonicalize(path)?;
        let src = self.load_file(&path)?;
        let eof = self.sm.eof_span(src);
        let mut out = Vec::new();
        self.run_file(src, 0, &mut out)?;
        Ok((out, eof))
    }

    fn load_file(&mut self, path: &Path) -> Result<SourceId> {
        if let Some(&id) = self.loaded.get(path) {
            return Ok(id);
        }
        let buf = fs::read_to_string(path)?;
        let id = self.sm.add_source(&buf, path.to_path_buf());
        self.loaded.insert(path.to_path_buf(), id);
        Ok(id)
    }

    /// Translation phase 4: walk a file's logical lines, executing directives
    /// under per-file conditional state and expanding live text lines into
    /// `out`.
    fn run_file(&mut self, src: SourceId, depth: usize, out: &mut Vec<PPToken>) -> Result<()> {
        let tokenized = LogicalSource::from_physical(src, self.sm.chars(src)).tokenize()?;
        let mut presumed = PresumedLocation::for_source(self.sm, src);
        let anchor = tokenized
            .first_span()
            .cloned()
            .unwrap_or_else(|| self.sm.eof_span(src));
        if depth == 0 {
            self.init_predefined(&anchor);
        }
        self.sync_location(&presumed, &anchor);

        let mut conds = CondStack::new();
        let mut lines = LineCursor::new(&tokenized);

        while let Some(line) = lines.next() {
            match line {
                Line::Directive { tokens, eol_phys } => {
                    let dir = Directive::parse(tokens, eol_phys);
                    if !conds.is_active() && !matches!(dir, Directive::Conditional { .. }) {
                        continue;
                    }
                    match dir {
                        Directive::Null => {}
                        Directive::Unknown(name) => {
                            return Err(name
                                .err("unknown or malformed preprocessing directive")
                                .into());
                        }
                        Directive::Conditional { kind, name, rest } => {
                            self.sync_location(&presumed, &name.span);
                            conds.step(kind, name, rest, |c| self.branch_value(c, name, rest))?;
                        }
                        Directive::Define { name, rest } => {
                            reject_predefined_target(rest)?;
                            directive::define(&mut self.macros, name, rest)?;
                        }
                        Directive::Undef { name, rest } => {
                            reject_predefined_target(rest)?;
                            directive::undef(&mut self.macros, name, rest)?;
                        }
                        Directive::Pragma { name, rest } => self.pragma(name, rest)?,
                        Directive::Line { name, rest, eol_phys } => {
                            self.sync_location(&presumed, &name.span);
                            self.line_directive(&mut presumed, name, rest, eol_phys)?;
                        }
                        Directive::Error { name, rest } => {
                            return Err(name.err(format_diagnostic(name, rest)).into());
                        }
                        Directive::Warning { name, rest } => {
                            self.sm.display(
                                &name.span,
                                Some(format_diagnostic(name, rest)),
                                crate::diagnostic::Level::WARNING,
                            );
                        }
                        Directive::Embed { name, rest } => {
                            self.sync_location(&presumed, &name.span);
                            out.extend(self.embed(src, name, rest)?);
                        }
                        Directive::Include { name, rest } => {
                            self.sync_location(&presumed, &name.span);
                            self.include(src, depth, name, rest, out)?;
                        }
                    }
                }
                Line::Text(tokens) => {
                    if conds.is_active() {
                        self.expand_text(tokens, &mut lines, &presumed, out)?;
                    }
                }
            }
        }

        conds.finish()
    }

    fn expand_text(
        &mut self,
        first_line: &[PPToken],
        lines: &mut LineCursor<'_>,
        presumed: &PresumedLocation,
        out: &mut Vec<PPToken>,
    ) -> Result<()> {
        let mut buf = first_line.to_vec();
        let mut pos = 0;

        while pos < buf.len() {
            let tok = &buf[pos];
            let expandable = tok.kind == PPKind::Ident
                && !tok.hs.hides(&tok.text)
                && self.macros.contains_key(&tok.text);
            if !expandable {
                pos += 1;
                continue;
            }

            if pos > 0 {
                out.extend(buf.drain(..pos));
                pos = 0;
            }

            fill_invocation(&mut buf, lines);

            if buf[0].hs.is_empty() {
                self.sync_location(presumed, &buf[0].span);
            }

            if !directive::try_expand_at(&mut buf, 0, &self.macros)? {
                pos = 1;
            }
        }

        out.extend(buf);
        Ok(())
    }

    fn branch_value(&self, condition: Condition, name: &PPToken, rest: &[PPToken]) -> Result<bool> {
        match condition {
            Condition::Expression => self.eval_condition(name, rest),
            Condition::Defined | Condition::NotDefined => {
                let [PPToken { text, kind: PPKind::Ident, .. }] = rest else {
                    return Err(name
                        .err(format!(
                            "expected exactly one identifier after `#{}`",
                            name.text
                        ))
                        .into());
                };
                Ok(self.macros.contains_key(text) != matches!(condition, Condition::NotDefined))
            }
        }
    }

    fn init_predefined(&mut self, anchor: &Span) {
        for &(name, value) in PREDEFINED_NUMBERS {
            self.set_predefined(name, PPKind::PPNumber, value.to_owned(), anchor.clone());
        }
    }

    fn set_predefined(&mut self, name: &str, kind: PPKind, text: String, span: Span) {
        let token = PPToken { text, kind, nl: false, ws: true, span, hs: HideSet::default() };
        let def = directive::MacroDef::parse(&[token])
            .expect("single-token predefined macro definition is valid");
        self.macros.insert(name.to_owned(), def);
    }

    fn sync_location(&mut self, presumed: &PresumedLocation, span: &Span) {
        let line = presumed.line(self.sm, span);
        self.set_predefined("__LINE__", PPKind::PPNumber, line.to_string(), span.clone());
        self.set_predefined(
            "__FILE__",
            PPKind::StrLit,
            presumed.file.clone(),
            span.clone(),
        );
    }

    fn pragma(&self, name: &PPToken, rest: &[PPToken]) -> Result<()> {
        // N3220 6.10.8: unknown non-STDC pragmas have no effect.
        if rest.first().is_none_or(|t| t.text != "STDC") {
            return Ok(());
        }
        let valid = match rest {
            [_, kind, value] => match kind.text.as_str() {
                "FP_CONTRACT" | "FENV_ACCESS" | "CX_LIMITED_RANGE" => {
                    matches!(value.text.as_str(), "ON" | "OFF" | "DEFAULT")
                }
                "FENV_ROUND" => matches!(
                    value.text.as_str(),
                    "FE_DOWNWARD"
                        | "FE_TONEAREST"
                        | "FE_TONEARESTFROMZERO"
                        | "FE_TOWARDZERO"
                        | "FE_UPWARD"
                        | "FE_DYNAMIC"
                ),
                "FENV_DEC_ROUND" => matches!(
                    value.text.as_str(),
                    "FE_DEC_DOWNWARD"
                        | "FE_DEC_TONEAREST"
                        | "FE_DEC_TONEARESTFROMZERO"
                        | "FE_DEC_TOWARDZERO"
                        | "FE_DEC_UPWARD"
                        | "FE_DEC_DYNAMIC"
                ),
                _ => false,
            },
            _ => false,
        };
        if !valid {
            return Err(rest
                .get(1)
                .unwrap_or(name)
                .err("invalid STDC pragma directive")
                .into());
        }
        // Floating and complex arithmetic are not implemented; these controls
        // have no effect on the supported integer translation subset.
        Ok(())
    }

    // N3220 6.10.6: update the current file's presumed line and optional file name.
    fn line_directive(
        &self,
        presumed: &mut PresumedLocation,
        name: &PPToken,
        rest: &[PPToken],
        eol_phys: usize,
    ) -> Result<()> {
        let mut line = rest.to_vec();
        directive::expand(&mut line, &self.macros)?;
        let Some(number) = line.first() else {
            return Err(name.err("expected line number in `#line` directive").into());
        };
        let digits = number.text.replace('\'', "");
        let new_line =
            if number.kind == PPKind::PPNumber && digits.bytes().all(|b| b.is_ascii_digit()) {
                digits
                    .parse::<u32>()
                    .ok()
                    .filter(|n| (1..=2147483647).contains(n))
            } else {
                None
            };
        let Some(new_line) = new_line else {
            return Err(number
                .err("invalid line number in `#line` directive")
                .into());
        };
        let new_file = if let Some(file) = line.get(1) {
            if file.kind != PPKind::StrLit || !file.text.starts_with('"') {
                return Err(file.err("expected file string in `#line` directive").into());
            }
            Some(file.text.clone())
        } else {
            None
        };
        if let Some(extra) = line.get(2) {
            return Err(extra.err("extra tokens in `#line` directive").into());
        }
        presumed.apply_line(self.sm, eol_phys, new_line, new_file);
        Ok(())
    }

    fn resource_operand(
        &self,
        current_src: SourceId,
        name: &PPToken,
        rest: &[PPToken],
    ) -> Result<(PathBuf, Vec<PPToken>)> {
        let mut operand = rest.to_vec();
        if !matches!(operand.first(), Some(PPToken { kind: PPKind::Header, .. })) {
            directive::expand(&mut operand, &self.macros)?;
        }
        let anchor = operand.first().unwrap_or(name);
        let (spelling, used) = match operand.first() {
            Some(t) if matches!(t.kind, PPKind::Header | PPKind::StrLit) => (t.text.clone(), 1),
            Some(t) if t.text == "<" => {
                let Some(end) = operand.iter().position(|t| t.text == ">") else {
                    return Err(anchor
                        .err("expected header name in preprocessing directive")
                        .into());
                };
                (
                    operand[..=end]
                        .iter()
                        .map(|t| t.text.as_str())
                        .collect::<String>(),
                    end + 1,
                )
            }
            _ => {
                return Err(anchor
                    .err("expected header name in preprocessing directive")
                    .into());
            }
        };
        let quoted = spelling.starts_with('"') && spelling.ends_with('"');
        if !(quoted || spelling.starts_with('<') && spelling.ends_with('>')) || spelling.len() <= 2
        {
            return Err(anchor
                .err("invalid header name in preprocessing directive")
                .into());
        }
        let header = &spelling[1..spelling.len() - 1];
        // N3220 6.10.3 and 6.10.4: quoted names search the includer's directory
        // first; the implementation's angle-header search directory is the cwd.
        let local = self
            .sm
            .path(current_src)
            .parent()
            .unwrap_or(Path::new("."))
            .join(header);
        let path = if quoted && local.is_file() {
            local
        } else {
            PathBuf::from(header)
        };
        Ok((path, operand[used..].to_vec()))
    }

    fn embed(
        &self,
        current_src: SourceId,
        name: &PPToken,
        rest: &[PPToken],
    ) -> Result<Vec<PPToken>> {
        let (path, parameters) = self.resource_operand(current_src, name, rest)?;
        let mut limit = None;
        let mut prefix = None;
        let mut suffix = None;
        let mut if_empty = None;
        let mut at = 0;
        while let Some(parameter) = parameters.get(at) {
            let slot = match parameter.text.as_str() {
                "limit" | "__limit__" => &mut limit,
                "prefix" | "__prefix__" => &mut prefix,
                "suffix" | "__suffix__" => &mut suffix,
                "if_empty" | "__if_empty__" => &mut if_empty,
                _ => return Err(parameter.err("unsupported embed parameter").into()),
            };
            if slot.is_some() {
                return Err(parameter.err("duplicate embed parameter").into());
            }
            if parameters.get(at + 1).is_none_or(|t| t.text != "(") {
                return Err(parameter
                    .err("expected parenthesized embed parameter")
                    .into());
            }
            let start = at + 2;
            at = start;
            let mut closers = vec![")"];
            while let Some(token) = parameters.get(at) {
                match token.text.as_str() {
                    "(" => closers.push(")"),
                    "[" => closers.push("]"),
                    "{" => closers.push("}"),
                    ")" | "]" | "}" => {
                        if closers.pop() != Some(token.text.as_str()) {
                            return Err(token.err("unbalanced embed parameter").into());
                        }
                    }
                    _ => {}
                }
                if closers.is_empty() {
                    break;
                }
                at += 1;
            }
            if !closers.is_empty() {
                return Err(parameter.err("unterminated embed parameter").into());
            }
            *slot = Some(parameters[start..at].to_vec());
            at += 1;
        }
        let max = if let Some(mut tokens) = limit {
            if let Some(t) = tokens.iter().find(|t| t.text == "defined") {
                return Err(t.err("`defined` is not permitted in embed limit").into());
            }
            directive::expand(&mut tokens, &self.macros)?;
            let value = Eval { tokens: &tokens, pos: 0, anchor: name, depth: 0 }.parse()?;
            if !value.is_unsigned() && (value.bits() as i64) < 0 {
                return Err(tokens
                    .first()
                    .unwrap_or(name)
                    .err("negative embed limit")
                    .into());
            }
            usize::try_from(value.bits()).unwrap_or(usize::MAX)
        } else {
            usize::MAX
        };
        // N3220 6.10.4: one resource byte maps to one unsigned-char value.
        let mut bytes = Vec::new();
        fs::File::open(path)
            .and_then(|file| file.take(max as u64).read_to_end(&mut bytes))
            .map_err(|e| name.err(format!("cannot read embed resource: {e}")))?;
        if bytes.is_empty() {
            let mut result = if_empty.unwrap_or_default();
            directive::expand(&mut result, &self.macros)?;
            return Ok(result);
        }
        let mut result = prefix.unwrap_or_default();
        for (i, byte) in bytes.into_iter().enumerate() {
            if i != 0 {
                let mut comma = name.clone();
                comma.text = ",".into();
                comma.kind = PPKind::Punct;
                comma.nl = false;
                result.push(comma);
            }
            let mut value = name.clone();
            value.text = byte.to_string();
            value.kind = PPKind::PPNumber;
            value.nl = false;
            result.push(value);
        }
        result.extend(suffix.unwrap_or_default());
        directive::expand(&mut result, &self.macros)?;
        Ok(result)
    }

    fn include(
        &mut self,
        current_src: SourceId,
        depth: usize,
        name: &PPToken,
        rest: &[PPToken],
        out: &mut Vec<PPToken>,
    ) -> Result<()> {
        if depth >= MAX_INCLUDE_DEPTH {
            return Err(name.err("include nesting exceeds 200").into());
        }
        let (path, trailing) = self.resource_operand(current_src, name, rest)?;
        if let Some(extra) = trailing.first() {
            return Err(extra.err("extra tokens in `#include` directive").into());
        }
        let anchor = rest.first().unwrap_or(name);
        let path = fs::canonicalize(&path)
            .map_err(|e| anchor.err(format!("cannot include {}: {e}", path.display())))?;
        let header = path.display();
        let src = self
            .load_file(&path)
            .map_err(|e| anchor.err(format!("cannot include {header}: {e}")))?;
        self.run_file(src, depth + 1, out)
    }

    // N3220 6.10.2p13 protects defined operands before ordinary replacement.
    fn eval_condition(&self, name: &PPToken, rest: &[PPToken]) -> Result<bool> {
        if rest.is_empty() {
            return Err(name
                .err(format!("`#{}` with no expression", name.text))
                .into());
        }
        let mut line = self.resolve_defined(rest);
        directive::expand(&mut line, &self.macros)?;
        let value = Eval { tokens: &line, pos: 0, anchor: name, depth: 0 }.parse()?;
        Ok(value.truthy())
    }

    // N3220 6.10.2p13: valid defined operands are protected from replacement.
    // A bare defined in an unused argument can disappear during replacement;
    // malformed surviving uses are diagnosed by Eval.
    fn resolve_defined(&self, tokens: &[PPToken]) -> Vec<PPToken> {
        let mut out = Vec::with_capacity(tokens.len());
        let mut i = 0;
        while i < tokens.len() {
            if tokens[i].kind == PPKind::Ident && tokens[i].text == "defined" {
                let matched = match &tokens[i + 1..] {
                    [PPToken { text, kind: PPKind::Ident, .. }, ..] => Some((text, 2)),
                    [
                        PPToken { text: l, kind: PPKind::Punct, .. },
                        PPToken { text, kind: PPKind::Ident, .. },
                        PPToken { text: r, kind: PPKind::Punct, .. },
                        ..,
                    ] if l == "(" && r == ")" => Some((text, 4)),
                    _ => None,
                };
                if let Some((name, used)) = matched {
                    out.push(PPToken {
                        text: if self.macros.contains_key(name) {
                            "1"
                        } else {
                            "0"
                        }
                        .to_owned(),
                        kind: PPKind::PPNumber,
                        nl: false,
                        ws: tokens[i].ws,
                        span: tokens[i].span.clone(),
                        hs: HideSet::default(),
                    });
                    i += used;
                    continue;
                }
            }
            out.push(tokens[i].clone());
            i += 1;
        }
        out
    }
}

/// An `#if` value: 6.10.1p6 does all arithmetic in `intmax_t`/`uintmax_t`
/// (i64/u64 here), and the usual arithmetic conversions at that width reduce
/// to "unsigned wins".
#[derive(Clone, Copy)]
enum PPInt {
    Signed(i64),
    Unsigned(u64),
}

impl PPInt {
    fn truthy(self) -> bool {
        self.bits() != 0
    }

    /// the raw two's-complement bits — the representation both signednesses
    /// share, so most operators can work on it directly
    fn bits(self) -> u64 {
        match self {
            PPInt::Signed(v) => v as u64,
            PPInt::Unsigned(v) => v,
        }
    }

    fn is_unsigned(self) -> bool {
        matches!(self, PPInt::Unsigned(_))
    }

    /// tag `bits` with a signedness
    fn of(unsigned: bool, bits: u64) -> PPInt {
        if unsigned {
            PPInt::Unsigned(bits)
        } else {
            PPInt::Signed(bits as i64)
        }
    }
}

/// C operator precedence for the `#if` grammar (a conditional-expression, so
/// no comma or assignment), as Pratt binding powers. `?:` is right-
/// associative and handled specially in `Eval::expr`.
fn infix_bp(op: &str) -> Option<u8> {
    Some(match op {
        "?" => 1,
        "||" => 2,
        "&&" => 3,
        "|" => 4,
        "^" => 5,
        "&" => 6,
        "==" | "!=" => 7,
        "<" | ">" | "<=" | ">=" => 8,
        "<<" | ">>" => 9,
        "+" | "-" => 10,
        "*" | "/" | "%" => 11,
        _ => return None,
    })
}

/// tighter than every infix operator: a unary operand is one atom
const UNARY_BP: u8 = 12;

/// A Pratt parser/folder for `#if` controlling expressions, run over the
/// already-`defined`-resolved, macro-expanded directive line.
struct Eval<'t> {
    tokens: &'t [PPToken],
    pos: usize,
    // A macro replacement can leave the controlling expression empty.
    anchor: &'t PPToken,
    depth: usize,
}

impl<'t> Eval<'t> {
    fn parse(mut self) -> Result<PPInt> {
        let value = self.expr(0, true)?;
        if let Some(t) = self.peek() {
            return Err(t.err("unexpected token in `#if` expression").into());
        }
        Ok(value)
    }

    fn peek(&self) -> Option<&'t PPToken> {
        self.tokens.get(self.pos)
    }

    fn next(&mut self) -> Option<&'t PPToken> {
        let t = self.tokens.get(self.pos);
        if t.is_some() {
            self.pos += 1;
        }
        t
    }

    fn end_err(&self) -> anyhow::Error {
        self.anchor.err("`#if` expression ends unexpectedly").into()
    }

    fn expect(&mut self, p: &str) -> Result<()> {
        match self.next() {
            Some(t) if t.kind == PPKind::Punct && t.text == p => Ok(()),
            Some(t) => Err(t.err(format!("expected `{p}` in `#if` expression")).into()),
            None => Err(self.end_err()),
        }
    }

    /// Fold an expression whose operators all bind at least as tightly as
    /// `min_bp`. `live` is false inside unevaluated operands (the untaken arm
    /// of `?:`, the short-circuited side of `&&`/`||`): parsing continues but
    /// value errors like division by zero must not fire there.
    fn expr(&mut self, min_bp: u8, live: bool) -> Result<PPInt> {
        if self.depth >= MAX_IF_EXPR_DEPTH {
            return Err(self
                .peek()
                .unwrap_or(self.anchor)
                .err(format!(
                    "`#if` expression nesting exceeds {MAX_IF_EXPR_DEPTH}"
                ))
                .into());
        }
        self.depth += 1;
        let result = self.expr_inner(min_bp, live);
        self.depth -= 1;
        result
    }

    fn expr_inner(&mut self, min_bp: u8, live: bool) -> Result<PPInt> {
        let mut lhs = self.atom(live)?;

        while let Some(t) = self.peek() {
            let bp = if t.kind == PPKind::Punct {
                infix_bp(&t.text)
            } else {
                None
            };
            let Some(bp) = bp else { break };
            if bp < min_bp {
                break;
            }
            self.pos += 1;

            lhs = match t.text.as_str() {
                "?" => {
                    let cond = lhs.truthy();
                    let mid = self.expr(0, live && cond)?;
                    self.expect(":")?;
                    // right-associative: the else-arm reparses at the same bp
                    let els = self.expr(bp, live && !cond)?;
                    PPInt::of(
                        mid.is_unsigned() || els.is_unsigned(),
                        if cond { mid.bits() } else { els.bits() },
                    )
                }
                "||" => {
                    let rhs = self.expr(bp + 1, live && !lhs.truthy())?;
                    PPInt::Signed((lhs.truthy() || rhs.truthy()) as i64)
                }
                "&&" => {
                    let rhs = self.expr(bp + 1, live && lhs.truthy())?;
                    PPInt::Signed((lhs.truthy() && rhs.truthy()) as i64)
                }
                _ => {
                    let rhs = self.expr(bp + 1, live)?;
                    binop(t, lhs, rhs, live)?
                }
            };
        }

        Ok(lhs)
    }

    fn atom(&mut self, live: bool) -> Result<PPInt> {
        let Some(t) = self.next() else {
            return Err(self.end_err());
        };

        if t.kind == PPKind::Punct {
            return match t.text.as_str() {
                "(" => {
                    let value = self.expr(0, live)?;
                    self.expect(")")?;
                    Ok(value)
                }
                "+" => self.expr(UNARY_BP, live),
                "-" => {
                    let v = self.expr(UNARY_BP, live)?;
                    Ok(PPInt::of(v.is_unsigned(), v.bits().wrapping_neg()))
                }
                "!" => Ok(PPInt::Signed(!self.expr(UNARY_BP, live)?.truthy() as i64)),
                "~" => {
                    let v = self.expr(UNARY_BP, live)?;
                    Ok(PPInt::of(v.is_unsigned(), !v.bits()))
                }
                _ => Err(t.err("expected a value in `#if` expression").into()),
            };
        }

        match t.kind {
            PPKind::PPNumber => match t.convert_pp_number()? {
                TokenKind::IntConst { value, suf, .. } => {
                    // an unsuffixed constant above intmax range lives as
                    // uintmax: exact for hex/octal (6.4.4.1's ladder); for
                    // decimal C calls it untypable, and we take gcc's reading
                    Ok(PPInt::of(suf.unsigned || value > i64::MAX as u64, value))
                }
                _ => Err(t.err("floating constant in `#if` expression").into()),
            },
            PPKind::CharConst => match t.convert_char_const()? {
                TokenKind::CharConst { value, .. } => Ok(PPInt::Signed(value as i64)),
                _ => unreachable!("convert_char_const yields CharConst"),
            },
            PPKind::Ident => match t.text.as_str() {
                // 6.10.1p6: boolean literals; p13: every identifier that
                // survives expansion evaluates as 0
                "true" => Ok(PPInt::Signed(1)),
                "false" => Ok(PPInt::Signed(0)),
                "defined" => Err(t
                    .err(if t.hs.is_empty() {
                        "expected an identifier after `defined`"
                    } else {
                        "`defined` produced by macro expansion"
                    })
                    .into()),
                "__has_include" | "__has_embed" | "__has_c_attribute" => {
                    Err(t.err(format!("`{}` is TBD", t.text)).into())
                }
                _ => Ok(PPInt::Signed(0)),
            },
            _ => Err(t.err("unexpected token in `#if` expression").into()),
        }
    }
}

/// Apply a binary operator under the usual arithmetic conversions at intmax
/// width: if either side is unsigned the operation is unsigned. Shifts take
/// the *left* operand's signedness (integer promotion, not conversion), and
/// comparisons yield signed 0/1. When `live` is false the operands come from
/// an unevaluated context: return a dummy without diagnosing.
fn binop(op: &PPToken, l: PPInt, r: PPInt, live: bool) -> Result<PPInt> {
    let unsigned = l.is_unsigned() || r.is_unsigned();
    if !live {
        // N3220 6.5.15: unevaluated arms still determine the result type.
        let unsigned = match op.text.as_str() {
            "<<" | ">>" => l.is_unsigned(),
            "==" | "!=" | "<" | ">" | "<=" | ">=" => false,
            _ => unsigned,
        };
        return Ok(PPInt::of(unsigned, 0));
    }

    // two's-complement wrapping arithmetic is signedness-agnostic on the raw
    // bits; only division, right shift, and ordering have to split
    Ok(match op.text.as_str() {
        "+" => PPInt::of(unsigned, l.bits().wrapping_add(r.bits())),
        "-" => PPInt::of(unsigned, l.bits().wrapping_sub(r.bits())),
        "*" => PPInt::of(unsigned, l.bits().wrapping_mul(r.bits())),
        "/" | "%" => {
            if r.bits() == 0 {
                return Err(op.err("division by zero in `#if` expression").into());
            }
            let bits = match (op.text.as_str(), unsigned) {
                ("/", true) => l.bits() / r.bits(),
                ("/", false) => (l.bits() as i64).wrapping_div(r.bits() as i64) as u64,
                ("%", true) => l.bits() % r.bits(),
                _ => (l.bits() as i64).wrapping_rem(r.bits() as i64) as u64,
            };
            PPInt::of(unsigned, bits)
        }
        "&" => PPInt::of(unsigned, l.bits() & r.bits()),
        "|" => PPInt::of(unsigned, l.bits() | r.bits()),
        "^" => PPInt::of(unsigned, l.bits() ^ r.bits()),
        "<<" | ">>" => {
            if (!r.is_unsigned() && (r.bits() as i64) < 0) || r.bits() >= 64 {
                return Err(op
                    .err("shift count out of range in `#if` expression")
                    .into());
            }
            let n = r.bits() as u32;
            let bits = match (op.text.as_str(), l.is_unsigned()) {
                ("<<", _) => l.bits() << n,
                (_, true) => l.bits() >> n,
                // arithmetic right shift for signed values
                _ => ((l.bits() as i64) >> n) as u64,
            };
            PPInt::of(l.is_unsigned(), bits)
        }
        cmp => {
            let ord = if unsigned {
                l.bits().cmp(&r.bits())
            } else {
                (l.bits() as i64).cmp(&(r.bits() as i64))
            };
            let value = match cmp {
                "==" => ord.is_eq(),
                "!=" => ord.is_ne(),
                "<" => ord.is_lt(),
                ">" => ord.is_gt(),
                "<=" => ord.is_le(),
                ">=" => ord.is_ge(),
                _ => unreachable!("infix_bp gates the operator set"),
            };
            PPInt::Signed(value as i64)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Run the full phase-1..4 pipeline (splice, comments, tokenize,
    /// directives + macro expansion) over a source string.
    fn try_preprocess_str(s: &str) -> Result<Vec<PPToken>> {
        let sm = SourceManager::new();
        let src = sm.add_source(s, std::path::PathBuf::from("test.c"));
        let mut out = Vec::new();
        Preprocessor::new(&sm).run_file(src, 0, &mut out)?;
        Ok(out)
    }

    fn preprocess_str(s: &str) -> Vec<PPToken> {
        try_preprocess_str(s).unwrap()
    }

    fn texts(tokens: &[PPToken]) -> Vec<&str> {
        tokens.iter().map(|t| t.text.as_str()).collect()
    }

    #[test]
    fn angle_include_after_macro_expansion() {
        let source = format!(
            "#define H <{}/c_test_files/preprocessor/pp_include_twice.h>\n#include H\n",
            env!("CARGO_MANIFEST_DIR")
        );
        assert_eq!(texts(&preprocess_str(&source)), ["x", "+=", "21", ";"]);
    }

    #[test]
    fn directive_diagnostics_have_spans() {
        for source in [
            "#123\n",
            "#line\n",
            "#line 0\n",
            "#line 10 L\"wide\"\n",
            "#pragma STDC FP_CONTRACT INVALID\n",
            "#undef __LINE__\n",
            "#define __STDC__ 0\n",
            "#if defined\n#endif\n",
            "#define D defined\n#if D X\n#endif\n",
        ] {
            let error = try_preprocess_str(source).unwrap_err();
            assert!(
                error.downcast_ref::<crate::diagnostic::Error>().is_some(),
                "{source}: {error}"
            );
        }
        assert!(preprocess_str("#\n%:\n#pragma unknown\n#pragma STDC FP_CONTRACT ON\n").is_empty());
    }

    #[test]
    fn expression_depth_is_bounded() {
        for (prefix, suffix) in [("(", ")"), ("!", ""), ("1?1:", "")] {
            let source = format!(
                "#if {}1{}\n#endif\n",
                prefix.repeat(50_000),
                suffix.repeat(50_000)
            );
            let err = try_preprocess_str(&source).unwrap_err();
            assert!(err.to_string().contains("nesting exceeds"), "{err}");
            assert!(err.downcast_ref::<crate::diagnostic::Error>().is_some());
        }
    }

    #[test]
    fn predefined_line_at_invocation() {
        let result = preprocess_str("#define L __LINE__\nL\nL\n");
        assert_eq!(texts(&result), ["2", "3"]);
    }

    #[test]
    fn skipped_directives_and_elifndef() {
        let result = preprocess_str(
            "#if 0\n#if ignored\n#else junk\n#endif junk\n#elifndef MISSING\nyes\n#elifdef ignored junk\nno\n#endif\n",
        );
        assert_eq!(texts(&result), ["yes"]);
    }

    #[test]
    fn define_and_expand() {
        let result = preprocess_str(
            "#define TIMES(a, b) ((a) * (b))\n#define SIX TIMES(2, 3)\nint x = SIX;\n",
        );

        #[rustfmt::skip]
        assert_eq!(
            texts(&result),
            ["int", "x", "=", "(", "(", "2", ")", "*", "(", "3", ")", ")", ";"]
        );
    }

    #[test]
    fn define_undef() {
        let result = preprocess_str("#define A 1\nA\n#undef A\nA\n");
        assert_eq!(texts(&result), ["1", "A"]);
    }

    #[test]
    fn define_terminates() {
        // hide sets, end to end: the painted survivor stays put
        let result = preprocess_str("#define x x\nx\n");
        assert_eq!(texts(&result), ["x"]);
        assert!(result[0].hs.hides("x"));
    }

    #[test]
    fn ifdef_and_ifndef() {
        let src = "#define A\n#ifdef A\nyes\n#endif\n#ifdef B\nno\n#endif\n";
        assert_eq!(texts(&preprocess_str(src)), ["yes"]);
        assert_eq!(texts(&preprocess_str("#ifndef B\nyes\n#endif\n")), ["yes"]);
    }

    #[test]
    fn include_guard() {
        // the classic pattern, twice over: the second copy is fully skipped
        let src = "#ifndef H\n#define H\nint x;\n#endif\n\
                   #ifndef H\nint y;\n#endif\n";
        assert_eq!(texts(&preprocess_str(src)), ["int", "x", ";"]);
    }

    #[test]
    fn elif_chains() {
        let src = "#if 0\na\n#elif 0\nb\n#elif 1\nc\n#else\nd\n#endif\n";
        assert_eq!(texts(&preprocess_str(src)), ["c"]);
        // once a branch is taken, later true branches stay dead
        let src = "#if 1\na\n#elif 1\nb\n#else\nc\n#endif\n";
        assert_eq!(texts(&preprocess_str(src)), ["a"]);
        let src = "#if 0\na\n#else\nb\n#endif\n";
        assert_eq!(texts(&preprocess_str(src)), ["b"]);
    }

    #[test]
    fn skipped_groups_are_inert() {
        // 6.10.1p7: nothing in a dead branch is evaluated, expanded, defined,
        // or even understood — only the conditional nesting is tracked
        let src = "#if 0\n\
                   #pragma junk\n\
                   #error nope\n\
                   #define X 1\n\
                   1/0\n\
                   #if UNDEFINED_JUNK / 0\ndeep\n#elif 1\ndeeper\n#endif\n\
                   #endif\n\
                   X\n";
        assert_eq!(texts(&preprocess_str(src)), ["X"]);
    }

    #[test]
    fn if_evaluator() {
        for (e, want) in [
            ("1 + 2 * 3 == 7", true),
            ("(1 + 2) * 3 == 7", false),
            ("10 % 4 == 2 && 10 / 4 == 2", true),
            // shifts are left-associative and bind tighter than comparison
            ("1 << 2 << 3 == 32", true),
            ("-1 < 0", true),
            // usual arithmetic conversions: -1 converts to huge unsigned
            ("-1 < 0u", false),
            ("-1 / 2u == 0x7FFFFFFFFFFFFFFF", true),
            ("0xFFFFFFFFFFFFFFFF == -1", true),
            ("-7 / 2 == -3 && -7 % 2 == -1", true),
            ("~0 == -1", true),
            ("'A' == 65", true),
            ("!0 && !!5", true),
            // untaken arms and short-circuited sides are not evaluated
            ("0 ? 1/0 : 2", true),
            ("1 || 1/0", true),
            ("0 && 1/0", false),
            // ?: is right-associative: 1 ? 0 : (…), not (1 ? 0 : 1) ? 1 : 1
            ("1 ? 0 : 1 ? 1 : 1", false),
            // == binds tighter than |
            ("(2 | 1 == 3) == 2", true),
            ("true && !false", true),
            // 6.10.1p13: unknown identifiers evaluate as 0
            ("garbage + 1 == 1", true),
        ] {
            let r = try_preprocess_str(&format!("#if {e}\nT\n#endif\n"))
                .unwrap_or_else(|err| panic!("`#if {e}` errored: {err}"));
            assert_eq!(!r.is_empty(), want, "`#if {e}` should be {want}");
        }
    }

    #[test]
    fn if_defined_and_macros() {
        let src = "#define FOO 10\n\
                   #if defined FOO && FOO > 5\na\n#endif\n\
                   #if defined(BAR) || FOO == 10\nb\n#endif\n\
                   #if !defined BAR && !defined(FOO)\nc\n#endif\n\
                   #undef FOO\n\
                   #if defined FOO\nd\n#endif\n";
        assert_eq!(texts(&preprocess_str(src)), ["a", "b"]);
    }

    #[test]
    fn cond_errors() {
        for src in [
            "#endif\n",
            "#else\n",
            "#elif 1\n",
            "#if 1\n#else\n#else\n#endif\n",
            "#if 1\n#else\n#elif 0\n#endif\n",
            "#if 1\n",
            "#if 1\n#endif junk\n",
            "#if 0\n#else junk\n#endif\n",
            "#ifdef\n#endif\n",
            "#ifdef A B\n#endif\n",
            "#if\n#endif\n",
            "#if 1/0\n#endif\n",
            "#if (1\n#endif\n",
            "#if 1 +\n#endif\n",
            "#if 1 2\n#endif\n",
            "#if 1 , 2\n#endif\n",
            "#if defined\n#endif\n",
            "#if defined(A\n#endif\n",
            "#if 1.5\n#endif\n",
            "#if \"s\"\n#endif\n",
            "#if 1 << 64\n#endif\n",
            "#if __has_include(<stdio.h>)\n#endif\n",
        ] {
            assert!(
                try_preprocess_str(src).is_err(),
                "`{}` should be rejected",
                src.escape_debug()
            );
        }
    }

    /// C23 6.10.5.5 EXAMPLE 3 (the parts without `#`/`##`) — the canonical
    /// hide-set torture test: self-reference (`f`, `z`), reference through
    /// other macros (`g` → `f`, `t`, `m(m)`), a body with an unbalanced paren
    /// (`h`), commas produced by expansion *not* splitting arguments (`w`),
    /// invocations formed across splice boundaries (`h 5)`, `t(...)(1)`), and
    /// lazy bodies observing `#undef`/redefinition (`x`).
    ///
    /// The standard prints the expected expansion:
    /// ```c
    /// f(2 * (y+1)) + f(2 * (f(2 * (z[0])))) % f(2 * (0)) + t(1);
    /// f(2 * (2+(3,4)-0,1)) | f(2 * (~ 5)) & f(2 * (0,1))^m(0,1);
    /// ```
    ///
    /// The snapshot holds the rendered token stream (nl/ws-flag spacing, so
    /// whitespace is approximate) followed by every token with its hide set.
    #[test]
    fn expansion_torture() {
        let result = preprocess_str(
            "#define x 3\n\
             #define f(a) f(x * (a))\n\
             #undef x\n\
             #define x 2\n\
             #define g f\n\
             #define z z[0]\n\
             #define h g(~\n\
             #define m(a) a(w)\n\
             #define w 0,1\n\
             #define t(a) a\n\
             f(y+1) + f(f(z)) % t(t(g)(0) + t)(1);\n\
             g(x+(3,4)-w) | h 5) & m(f)^m(m);\n",
        );

        let mut rendered = String::new();
        for t in &result {
            if t.nl {
                rendered.push('\n');
            } else if t.ws {
                rendered.push(' ');
            }
            rendered.push_str(&t.text);
        }

        let listing: Vec<String> = result.iter().map(|t| format!("{t:?}")).collect();
        insta::assert_snapshot!(format!(
            "{}\n\n{}",
            rendered.trim_start(),
            listing.join("\n")
        ));
    }

    #[test]
    fn line_directive_and_file_macro() {
        let src = "\
__LINE__ __FILE__
#line 100 \"virtual.c\"
__LINE__ __FILE__
__LINE__
#line 200
__LINE__ __FILE__
#line 1'000 \"sep.c\"
__LINE__ __FILE__
#define N 50
#define F \"macro.c\"
#line N F
__LINE__ __FILE__
#define HERE_LINE __LINE__
#define HERE_FILE __FILE__
HERE_LINE HERE_FILE
#if __LINE__ == 54 && defined(__FILE__)
ok
#endif
#if 0
#line 999 \"ignored.c\"
#endif
__LINE__ __FILE__
#line \\
77
__LINE__
#line 88 /*
*/
__LINE__
";
        let toks = preprocess_str(src);
        assert_eq!(
            texts(&toks),
            [
                "1",
                "\"test.c\"",
                "100",
                "\"virtual.c\"",
                "101",
                "200",
                "\"virtual.c\"",
                "1000",
                "\"sep.c\"",
                "50",
                "\"macro.c\"",
                "53",
                "\"macro.c\"",
                "ok",
                "60",
                "\"macro.c\"",
                "77",
                "88",
            ]
        );
        assert_eq!(toks[1].kind, PPKind::StrLit);
        assert_eq!(toks[3].kind, PPKind::StrLit);

        // Verify `__FILE__` promotes and participates in phase-6 concatenation.
        let promoted = super::super::promote_all(preprocess_str(
            "#line 1 \"dir\\\\file.c\"\n__FILE__ \":1\"\n",
        ))
        .unwrap();
        assert_eq!(promoted.len(), 1);
        assert!(matches!(
            &promoted[0].kind,
            TokenKind::StrLit { value, .. } if value == b"dir\\file.c:1"
        ));
    }

    fn with_temp_dir(name: &str, f: impl FnOnce(&Path)) {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT_DIR: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "chellsey-pp-{name}-{}-{}",
            std::process::id(),
            NEXT_DIR.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(&dir)));
        let _ = fs::remove_dir_all(&dir);
        if let Err(payload) = result {
            std::panic::resume_unwind(payload);
        }
    }

    #[test]
    fn line_and_file_scoped_across_include() {
        with_temp_dir("line-file", |dir| {
            let inner = dir.join("inner.h");
            let outer = dir.join("outer.c");
            fs::write(
                &inner,
                "__LINE__ __FILE__\n#line 500 \"in_virtual.h\"\n__LINE__ __FILE__\n#define CALLER_FILE __FILE__\n#define CALLER_LINE __LINE__\n",
            )
            .unwrap();
            fs::write(
                &outer,
                "#line 100 \"out_virtual.c\"\n__LINE__ __FILE__\n#include \"inner.h\"\n__LINE__ __FILE__\nCALLER_LINE CALLER_FILE\n",
            )
            .unwrap();

            let sm = SourceManager::new();
            let (toks, _) = Preprocessor::new(&sm).process(&outer).unwrap();
            let inner_lit = quote_file_name(&fs::canonicalize(&inner).unwrap());
            assert_eq!(
                texts(&toks),
                [
                    "100",
                    "\"out_virtual.c\"",
                    "1",
                    inner_lit.as_str(),
                    "500",
                    "\"in_virtual.h\"",
                    "102",
                    "\"out_virtual.c\"",
                    "103",
                    "\"out_virtual.c\"",
                ]
            );
        });
    }

    #[test]
    fn diagnostics_report_physical_location_after_line_directive() {
        let sm = SourceManager::new();
        let src = sm.add_source(
            "#line 999 \"fake.c\"\n#error boom\n",
            PathBuf::from("real.c"),
        );
        let mut out = Vec::new();
        let err = Preprocessor::new(&sm)
            .run_file(src, 0, &mut out)
            .unwrap_err();
        let diag = err.downcast_ref::<crate::diagnostic::Error>().unwrap();
        assert_eq!(sm.line_of_start(&diag.span), 2);
        assert_eq!(sm.path(src), Path::new("real.c"));
    }

    #[test]
    fn predefined_file_cannot_be_defined_or_undefined() {
        for bad in ["#define __FILE__ \"x\"\n", "#undef __FILE__\n"] {
            let err = try_preprocess_str(bad).unwrap_err();
            assert!(
                err.to_string()
                    .contains("predefined macro cannot be defined or undefined"),
                "{bad}: {err}"
            );
            assert!(err.downcast_ref::<crate::diagnostic::Error>().is_some());
        }
    }

    #[test]
    fn multiline_invocation_stops_at_directive() {
        let src = "\
#define ADD(a, b) ((a) + (b))
ADD(1,
    2)
ADD
(3, 4)
ADD(5
#define X 9
, 6)
X
";
        let toks = preprocess_str(src);
        assert_eq!(
            texts(&toks),
            [
                "(", "(", "1", ")", "+", "(", "2", ")", ")", "(", "(", "3", ")", "+", "(", "4",
                ")", ")", "ADD", "(", "5", ",", "6", ")", "9",
            ]
        );
    }

    #[test]
    fn macro_produced_hash_is_not_directive_and_skipped_include_is_not_opened() {
        let src = "\
#define HASH #
HASH define X 1
X
#if 0
#include \"does_not_exist_anywhere_12345.h\"
#endif
";
        assert_eq!(texts(&preprocess_str(src)), ["#", "define", "X", "1", "X"]);
    }

    #[test]
    fn conditionals_must_balance_within_one_file() {
        with_temp_dir("cond-balance", |dir| {
            let inc = dir.join("unbalanced.h");
            let main = dir.join("main.c");
            fs::write(&inc, "#if 1\nint a;\n").unwrap();
            fs::write(&main, "#include \"unbalanced.h\"\n#endif\n").unwrap();

            let sm = SourceManager::new();
            let err = Preprocessor::new(&sm).process(&main).unwrap_err();
            assert!(
                err.to_string()
                    .contains("unterminated conditional directive")
            );
        });
    }
}
