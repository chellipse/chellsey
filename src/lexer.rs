// Does not currently handle UAX #31 (https://www.unicode.org/reports/tr31/).
use std::path::Path;

use anyhow::{Result, anyhow};
use constcat::concat_slices;

mod dfa;
mod directive;
mod preprocess;
mod token;

pub use preprocess::{MacroOption, OptimizationLevel, PPOptions};
pub use token::*;

use crate::diagnostic::{SourceId, SourceManager, Span};
use crate::types::{FxHashMap, LangMode, Std};

// 6.4.2

const LOWER: &[char] = &[
    'a', 'b', 'c', 'd', 'e', 'f', 'g', 'h', 'i', 'j', 'k', 'l', 'm', 'n', 'o', 'p', 'q', 'r', 's',
    't', 'u', 'v', 'w', 'x', 'y', 'z',
];

const UPPER: &[char] = &[
    'A', 'B', 'C', 'D', 'E', 'F', 'G', 'H', 'I', 'J', 'K', 'L', 'M', 'N', 'O', 'P', 'Q', 'R', 'S',
    'T', 'U', 'V', 'W', 'X', 'Y', 'Z',
];

const NON_DIGIT: &[char] = concat_slices!([char]: &['_'], LOWER, UPPER);

const DIGIT: &[char] = &['0', '1', '2', '3', '4', '5', '6', '7', '8', '9'];

const DIGIT_AND_NON_DIGIT: &[char] = concat_slices!([char]: NON_DIGIT, DIGIT);

const SIMPLE_ESCAPES: &[char] = &['\'', '"', '?', '\\', 'a', 'b', 'f', 'n', 'r', 't', 'v'];
const OCTAL: &[char] = &['0', '1', '2', '3', '4', '5', '6', '7'];
// TODO: compare asm from HEX.contains(x) with is_ascii_hexdigit, is_digit, etc
const HEX: &[char] = &[
    '0', '1', '2', '3', '4', '5', '6', '7', '8', '9', 'a', 'b', 'c', 'd', 'e', 'f', 'A', 'B', 'C',
    'D', 'E', 'F',
];

const VA_ARGS: &str = "__VA_ARGS__";
const VA_OPT: &str = "__VA_OPT__";

/// The tokens of a translation unit, its end, and its `#pragma pack`
/// changes: from the token index of each on, the maximum alignment of a
/// member of a record whose definition ends there (`None`: natural).
#[derive(Debug)]
pub struct TokenStream {
    pub tokens: Vec<Token>,
    pub eof: Span,
    pub pack: Vec<(usize, Option<u64>)>,
    pub visibility: Vec<(usize, Option<crate::types::Visibility>)>,
    pub fenv_access: Vec<(usize, (bool, Span))>,
    pub location_builtins: FxHashMap<usize, LocationBuiltin>,
}

#[derive(Debug, Clone)]
pub enum LocationBuiltin {
    Line(u64),
    File(Vec<u8>),
}

pub struct Lexer<'a> {
    sm: &'a SourceManager,
    mode: LangMode,
    options: PPOptions,
}

impl<'a> Lexer<'a> {
    pub fn new(sm: &'a SourceManager, mode: LangMode) -> Self {
        Self { sm, mode, options: PPOptions::default() }
    }

    /// Include search directories and `-D`/`-U` macros.
    pub fn with_options(mut self, options: &PPOptions) -> Self {
        self.options = options.clone();
        self
    }

    fn preprocessor(&self) -> preprocess::Preprocessor<'a> {
        preprocess::Preprocessor::new(self.sm, self.mode).with_options(&self.options)
    }

    pub fn lex(self, path: impl AsRef<Path>) -> Result<TokenStream> {
        // translation phases 1–4 live in the `Preprocessor`
        let out = self.preprocessor().process(path)?;
        let pack = promoted_positions(&out.tokens, out.pack);
        let visibility = promoted_positions(&out.tokens, out.visibility);
        let location_builtins = promoted_positions(&out.tokens, out.location_builtins)
            .into_iter()
            .collect();
        let fenv_access = promoted_positions(
            &out.tokens,
            out.fenv_access
                .into_iter()
                .map(|(at, on, span)| (at, (on, span)))
                .collect(),
        );
        Ok(TokenStream {
            tokens: promote_all(out.tokens, self.mode)?,
            eof: out.eof,
            pack,
            visibility,
            fenv_access,
            location_builtins,
        })
    }

    /// `-E`: phases 1–4 only, printed as C source text; `line_markers` off
    /// is `-P`.
    pub fn preprocess(self, path: impl AsRef<Path>, line_markers: bool) -> Result<String> {
        self.preprocessor().print(path, line_markers)
    }

    /// `-dM`: phases 1–4, then every macro definition in gcc's spelling.
    pub fn dump_macros(self, path: impl AsRef<Path>) -> Result<String> {
        self.preprocessor().dump_macros(path)
    }
}

/// Carry positions in the pp-token stream (each with its payload) over to
/// the token stream `promote_all` makes of it, where a run of adjacent
/// string literals is one token.
fn promoted_positions<T>(tokens: &[PPToken], at: Vec<(usize, T)>) -> Vec<(usize, T)> {
    let mut joined = 0;
    let mut at = at.into_iter().peekable();
    let mut out = Vec::new();
    for (i, tok) in tokens.iter().enumerate() {
        while let Some((_, v)) = at.next_if(|(pos, _)| *pos <= i) {
            out.push((i - joined, v));
        }
        if i > 0 && tok.kind == PPKind::StrLit && tokens[i - 1].kind == PPKind::StrLit {
            joined += 1;
        }
    }
    out.extend(at.map(|(_, v)| (tokens.len() - joined, v)));
    out
}

/// Phases 5–7: promote each preprocessing token into a real token, and
/// (phase 6) concatenate adjacent string literals into one token whose span
/// covers the whole run. Mixed prefixes follow 6.4.5p5: unprefixed adopts the
/// other's prefix, conflicting prefixes are an error, and each token's escapes
/// decode separately under the combined encoding.
fn promote_all(tokens: Vec<PPToken>, mode: LangMode) -> Result<Vec<Token>> {
    let mut result: Vec<Token> = Vec::with_capacity(tokens.len());
    let mut i = 0;

    while i < tokens.len() {
        if tokens[i].kind != PPKind::StrLit {
            // `promote` yields a span-carrying `diagnostic::Error`; `?` folds it
            // into `anyhow`, and `main` resolves it against `SOURCES`.
            result.push(tokens[i].promote(mode)?);
            i += 1;
            continue;
        }
        let start = i;
        let mut enc = StrEnc::Plain;
        while i < tokens.len() && tokens[i].kind == PPKind::StrLit {
            let (tok_enc, _) = tokens[i].str_lit_parts();
            if tok_enc != StrEnc::Plain {
                if enc == StrEnc::Plain {
                    enc = tok_enc;
                } else if enc != tok_enc {
                    return Err(tokens[i]
                        .err("unsupported non-standard concatenation of string literals")
                        .into());
                }
            }
            i += 1;
        }
        let mut value = Vec::new();
        for tok in &tokens[start..i] {
            tok.encode_str_lit(enc, mode, &mut value)?;
        }
        let span = tokens[start].span.union(&tokens[i - 1].span);
        result.push(Token { kind: TokenKind::StrLit { value, enc }, span });
    }

    Ok(result)
}

/// Source text after translation phases 1 and 2 (N3220 5.1.1.2): CRLF endings
/// are normalized to `\n` and backslash-newline pairs are spliced out. Each
/// logical character retains its physical offset so spans are computed in O(1).
pub(crate) struct LogicalSource {
    src: SourceId,
    physical_len: usize,
    chars: Vec<char>,
    phys: Vec<usize>,
}

#[derive(Debug, Clone, Copy)]
struct LineRange {
    start: usize,
    end: usize,
    eol_phys: usize,
}

#[derive(Clone, Copy)]
pub(crate) struct LogicalLine<'a> {
    pub tokens: &'a [PPToken],
    pub eol_phys: usize,
}

/// Phase 3 output: preprocessing tokens grouped into non-empty logical lines,
/// each carrying the physical offset of its terminating newline (or EOF).
pub(crate) struct TokenizedSource {
    tokens: Vec<PPToken>,
    lines: Vec<LineRange>,
}

impl TokenizedSource {
    pub(crate) fn line(&self, idx: usize) -> Option<LogicalLine<'_>> {
        let range = *self.lines.get(idx)?;
        Some(LogicalLine {
            tokens: &self.tokens[range.start..range.end],
            eol_phys: range.eol_phys,
        })
    }

    #[cfg(test)]
    pub(crate) fn into_tokens(self) -> Vec<PPToken> {
        self.tokens
    }
}

#[derive(Clone, Copy)]
pub(crate) enum LexMode {
    Normal,
    HeaderName,
    PasteSingle,
}

/// Tracks line offsets where an unterminated string or character literal
/// already scanned to EOL/EOF without closing, preventing O(N^2) rescans on
/// pathological lines full of escaped quotes (`\"\"\"...`).
#[derive(Default)]
struct LiteralSkip {
    str_until: usize,
    chr_until: usize,
}

/// Recognize one preprocessing token at the start of `slice` by maximal munch
/// (N3220 6.4p4). `HeaderName` enables header-name recognition (6.4.7p1) with
/// precedence over string literals; `PasteSingle` requires a single non-`Other`
/// token consuming all of `slice` (6.10.5.3p3).
/// The quote opening a (possibly prefixed) string/character literal at the
/// start of `slice`, with the prefix length: `None` for ordinary tokens.
/// Whether an identifier spelling contains a UCN decoding to `$`.
fn contains_dollar_ucn(slice: &[char]) -> bool {
    let mut i = 0;
    while i < slice.len() {
        if slice[i] == '\\'
            && let Some((ch, len)) = dfa::decode_ucn(&slice[i..])
        {
            if ch == '$' {
                return true;
            }
            i += len;
        } else {
            i += 1;
        }
    }
    false
}

fn literal_quote(slice: &[char], lang: LangMode) -> Option<(char, usize)> {
    match slice {
        [q @ ('"' | '\''), ..] => Some((*q, 0)),
        ['u', '8', '"', ..] => Some(('"', 2)),
        ['u', '8', '\'', ..] if lang.std >= Std::C23 => Some(('\'', 2)),
        ['u' | 'U' | 'L', q @ ('"' | '\''), ..] => Some((*q, 1)),
        _ => None,
    }
}

pub(crate) fn lex_pp_token(slice: &[char], mode: LexMode) -> Option<(usize, PPKind)> {
    lex_pp_token_with(slice, mode, 0, None)
}

fn lex_pp_token_with(
    slice: &[char],
    mode: LexMode,
    offset: usize,
    mut skip: Option<&mut LiteralSkip>,
) -> Option<(usize, PPKind)> {
    let mut best: Option<(usize, PPKind)> = None;
    let mut consider = |res: std::result::Result<usize, dfa::DfaError>, kind: PPKind| {
        if let Ok(len) = res
            && best.is_none_or(|(best_len, _)| len > best_len)
        {
            best = Some((len, kind));
        }
    };

    if matches!(mode, LexMode::HeaderName) {
        consider(dfa::dfa_header_name(slice), PPKind::Header);
    }
    consider(dfa::dfa_identifier(slice), PPKind::Ident);
    consider(dfa::dfa_pp_number(slice), PPKind::PPNumber);
    if skip.as_deref().is_none_or(|s| offset >= s.chr_until) {
        match dfa::scan_character_constant(slice) {
            dfa::LitScan::Matched(len) => consider(Ok(len), PPKind::CharConst),
            dfa::LitScan::Unterminated(end) => {
                if let Some(s) = skip.as_deref_mut() {
                    s.chr_until = offset + end;
                }
            }
            dfa::LitScan::Invalid => {}
        }
    }
    if skip.as_deref().is_none_or(|s| offset >= s.str_until) {
        match dfa::scan_string_literal(slice) {
            dfa::LitScan::Matched(len) => consider(Ok(len), PPKind::StrLit),
            dfa::LitScan::Unterminated(end) => {
                if let Some(s) = skip.as_deref_mut() {
                    s.str_until = offset + end;
                }
            }
            dfa::LitScan::Invalid => {}
        }
    }
    consider(dfa::dfa_punctuator(slice), PPKind::Punct);
    consider(dfa::dfa_ucn(slice), PPKind::UCN);
    if !matches!(mode, LexMode::PasteSingle) {
        consider(dfa::dfa_other(slice), PPKind::Other);
    }

    match mode {
        LexMode::PasteSingle => best.filter(|&(len, _)| len == slice.len()),
        LexMode::Normal | LexMode::HeaderName => best,
    }
}

// N3220 6.4.7p1: header-name tokens are recognized only after `#include` or
// `#embed` (or gcc's `#include_next`), or immediately after `__has_include(` /
// `__has_embed(` on `#if` / `#elif` lines.
fn is_header_name_context(line_tokens: &[PPToken]) -> bool {
    match line_tokens {
        [hash, dir]
            if hash.is_punct(Punct::Hash)
                && dir.kind == PPKind::Ident
                && matches!(dir.text.as_str(), "include" | "include_next" | "embed") =>
        {
            true
        }
        [hash, dir, .., op, lparen]
            if hash.is_punct(Punct::Hash)
                && dir.kind == PPKind::Ident
                && matches!(dir.text.as_str(), "if" | "elif")
                && op.kind == PPKind::Ident
                && matches!(
                    op.text.as_str(),
                    "__has_include" | "__has_include_next" | "__has_embed"
                )
                && lparen.is_punct(Punct::LParen) =>
        {
            true
        }
        _ => false,
    }
}

/// The replacement character of a trigraph `??third` (5.2.1.1p1).
fn trigraph_replacement(third: char) -> Option<char> {
    Some(match third {
        '=' => '#',
        '(' => '[',
        '/' => '\\',
        ')' => ']',
        '\'' => '^',
        '<' => '{',
        '!' => '|',
        '>' => '}',
        '-' => '~',
        _ => return None,
    })
}

impl LogicalSource {
    /// Apply translation phases 1 and 2 to a physical character buffer:
    /// trigraph replacement (5.2.1.1, when `trigraphs`) and line
    /// splicing, in that phase order, scanned strictly left to right so
    /// neither `??/` formed only after a splice nor a plain splice
    /// spanning a trigraph is mistaken for the other phase.
    pub(crate) fn from_physical(src: SourceId, physical: &[char], trigraphs: bool) -> Self {
        let mut out = Self {
            src,
            physical_len: physical.len(),
            chars: Vec::with_capacity(physical.len()),
            phys: Vec::with_capacity(physical.len()),
        };
        let mut i = 0;
        while i < physical.len() {
            if trigraphs
                && let ['?', '?', third, ..] = &physical[i..]
                && let Some(repl) = trigraph_replacement(*third)
            {
                // `??/` becomes a backslash, which then splices per
                // phase 2 when a newline (any spelling) follows it
                if repl == '\\' {
                    match &physical[i + 3..] {
                        ['\n', ..] => {
                            i += 4;
                            continue;
                        }
                        ['\r', '\n', ..] => {
                            i += 5;
                            continue;
                        }
                        ['\r', ..] => {
                            i += 4;
                            continue;
                        }
                        _ => {}
                    }
                }
                out.push(repl, i);
                i += 3;
                continue;
            }
            match &physical[i..] {
                ['\\', '\n', ..] => i += 2,
                ['\\', '\r', '\n', ..] => i += 3,
                ['\\', '\r', ..] => i += 2,
                ['\r', '\n', ..] => {
                    out.push('\n', i + 1);
                    i += 2;
                }
                ['\r', ..] => {
                    out.push('\n', i);
                    i += 1;
                }
                [c, ..] => {
                    out.push(*c, i);
                    i += 1;
                }
                [] => break,
            }
        }
        out
    }

    fn push(&mut self, ch: char, phys: usize) {
        self.chars.push(ch);
        self.phys.push(phys);
    }

    fn span(&self, start: usize, len: usize) -> Span {
        debug_assert!(len > 0 && start + len <= self.phys.len());
        self.src.span(self.phys[start], self.phys[start + len - 1])
    }

    fn span_to_eof(&self, start: usize) -> Span {
        let lo = self.phys[start];
        let hi = self.physical_len.saturating_sub(1);
        self.src.span(lo, hi.max(lo))
    }

    /// Translation phase 3 (N3220 5.1.1.2p3): replace comments with single
    /// spaces and decompose the logical source into preprocessing tokens.
    pub(crate) fn tokenize(&self, lang: LangMode) -> Result<TokenizedSource> {
        let mut i = 0;
        let mut tokens: Vec<PPToken> = Vec::new();
        let mut lines: Vec<LineRange> = Vec::new();
        let mut line_start = 0;
        let mut nl = true;
        let mut ws = true;
        let mut lit_skip = LiteralSkip::default();
        // End offsets of strictly-invalid (e.g. bad-escape) literals that
        // were closed leniently: tokens inside them are decomposed as
        // before, and their closing quote must not be re-read as the
        // opening quote of an unterminated literal.
        let mut invalid_str_until = 0usize;
        let mut invalid_chr_until = 0usize;

        while i < self.chars.len() {
            let slice = &self.chars[i..];

            if matches!(slice, ['/', '*' | '/', ..]) {
                let len = dfa::dfa_comment(slice).map_err(|_| {
                    self.span_to_eof(i)
                        .into_error(anyhow!("unterminated comment"))
                })?;
                ws = true;
                i += len;
                continue;
            }

            // Phase 3 requires every literal to terminate on its line,
            // even in macro arguments that are dropped unused or in
            // skipped groups; validate here, not only at promotion.
            // Strictly-invalid but closed literals (`"\z"`, `''`) keep
            // the old decomposition (promotion diagnoses them if used).
            if let Some((quote, prefix_len)) = literal_quote(slice, lang) {
                let until = if quote == '"' {
                    invalid_str_until
                } else {
                    invalid_chr_until
                };
                if i >= until {
                    let scan = if quote == '"' {
                        dfa::scan_string_literal(slice)
                    } else {
                        dfa::scan_character_constant(slice)
                    };
                    // the `'` that ended a pp-number before C23 (see below)
                    let separator = lang.std < Std::C23
                        && !ws
                        && tokens.last().is_some_and(|t| t.kind == PPKind::PPNumber);
                    let unterminated = |len: usize| {
                        self.span(i, len.max(1)).into_error(anyhow!(
                            "unterminated {} literal: missing terminating {quote} character{}",
                            if quote == '"' { "string" } else { "character" },
                            if separator {
                                " (digit separators require C23)"
                            } else {
                                ""
                            }
                        ))
                    };
                    match scan {
                        dfa::LitScan::Matched(_) => {}
                        dfa::LitScan::Unterminated(end) => {
                            return Err(unterminated(end).into());
                        }
                        dfa::LitScan::Invalid => {
                            let mut j = prefix_len + 1;
                            let mut closing = None;
                            while j < slice.len() {
                                match slice[j] {
                                    '\n' => break,
                                    '\\' => j += 2,
                                    c if c == quote => {
                                        closing = Some(j);
                                        break;
                                    }
                                    _ => j += 1,
                                }
                            }
                            match closing {
                                Some(j) => {
                                    if quote == '"' {
                                        invalid_str_until = i + j + 1;
                                    } else {
                                        invalid_chr_until = i + j + 1;
                                    }
                                }
                                None => {
                                    return Err(unterminated(j.min(slice.len())).into());
                                }
                            }
                        }
                    }
                }
            }

            let mode = if is_header_name_context(&tokens[line_start..]) {
                LexMode::HeaderName
            } else {
                LexMode::Normal
            };

            if let Some((mut len, mut kind)) =
                lex_pp_token_with(slice, mode, i, Some(&mut lit_skip))
            {
                // Before C23 (C17 6.4.8, 6.4.4.4) a pp-number has no digit
                // separators, so it ends at a `'`, and `u8'x'` is the
                // identifier `u8` followed by a character constant.
                if lang.std < Std::C23 {
                    match kind {
                        PPKind::PPNumber => {
                            len = slice[..len].iter().position(|&c| c == '\'').unwrap_or(len);
                        }
                        PPKind::CharConst if slice.starts_with(&['u', '8']) => {
                            (len, kind) = (2, PPKind::Ident);
                        }
                        _ => {}
                    }
                }
                // C23 identifiers are XID only: a UCN naming `$` is invalid
                // there (plain `$` remains a GNU extension in every mode,
                // and pre-C23 a UCN may name it, 6.4.3p2)
                if kind == PPKind::Ident
                    && lang.std >= Std::C23
                    && contains_dollar_ucn(&slice[..len])
                {
                    return Err(self
                        .span(i, len)
                        .into_error(anyhow!(
                            "universal character `$` is not valid in an identifier"
                        ))
                        .into());
                }
                let span = self.span(i, len);
                let (text, spelling) = if kind == PPKind::Ident {
                    let text = dfa::normalize_ident(&slice[..len]);
                    let raw: String = slice[..len].iter().collect();
                    let spelling = (raw != text).then_some(raw);
                    (text, spelling)
                } else {
                    (slice[..len].iter().collect(), None)
                };
                i += len;
                tokens.push(PPToken { text, spelling, kind, nl, ws, span, hs: HideSet::default() });
                nl = false;
                ws = false;
            } else {
                match self.chars[i] {
                    '\n' => {
                        if tokens.len() > line_start {
                            lines.push(LineRange {
                                start: line_start,
                                end: tokens.len(),
                                eol_phys: self.phys[i],
                            });
                            line_start = tokens.len();
                        }
                        nl = true;
                        ws = true;
                    }
                    ' ' | '\t' | '\x0B' | '\x0C' => {
                        ws = true;
                    }
                    _ => {}
                }
                i += 1;
            }
        }

        if tokens.len() > line_start {
            lines.push(LineRange {
                start: line_start,
                end: tokens.len(),
                eol_phys: self.physical_len,
            });
        }

        Ok(TokenizedSource { tokens, lines })
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    pub fn tokenize(s: &str) -> Vec<PPToken> {
        let sm = SourceManager::new();
        let src = sm.add_source(s, PathBuf::from("<test>"));
        LogicalSource::from_physical(src, sm.chars(src), LangMode::default().trigraphs())
            .tokenize(LangMode::default())
            .unwrap()
            .into_tokens()
    }

    // a `#pragma pack` position past joined string literals moves back by
    // the joins; one at the end stays at the end
    #[test]
    fn pragma_positions_follow_string_literal_joins() {
        let toks = tokenize(r#"a "b" "c" "d" e"#);
        let at = promoted_positions(&toks, vec![(0, 'x'), (1, 'y'), (4, 'z'), (5, 'w')]);
        assert_eq!(at, vec![(0, 'x'), (1, 'y'), (2, 'z'), (3, 'w')]);
    }

    /// `span` and `hs` are ignored by `PPToken`'s `PartialEq`, so use dummies.
    pub fn tok(text: &str, kind: PPKind, nl: bool, ws: bool) -> PPToken {
        PPToken {
            text: text.to_string(),
            spelling: None,
            kind,
            nl,
            ws,
            span: Span { start: 0, end: 0, src: 0 },
            hs: HideSet::default(),
        }
    }

    #[test]
    fn header_precedence() {
        const S: &str = r#"#include "1/a.c"
    #include <2/a.h>
    include <2/a.h>
    include "2/a.h""#;

        let result = tokenize(S);

        let expected = vec![
            tok("#", PPKind::Punct, true, true),
            tok("include", PPKind::Ident, false, false),
            tok("\"1/a.c\"", PPKind::Header, false, true),
            tok("#", PPKind::Punct, true, true),
            tok("include", PPKind::Ident, false, false),
            tok("<2/a.h>", PPKind::Header, false, true),
            tok("include", PPKind::Ident, true, true),
            tok("<", PPKind::Punct, false, true),
            tok("2", PPKind::PPNumber, false, false),
            tok("/", PPKind::Punct, false, false),
            tok("a", PPKind::Ident, false, false),
            tok(".", PPKind::Punct, false, false),
            tok("h", PPKind::Ident, false, false),
            tok(">", PPKind::Punct, false, false),
            tok("include", PPKind::Ident, true, true),
            tok("\"2/a.h\"", PPKind::StrLit, false, true),
        ];

        assert_eq!(result, expected, "{result:?} != {expected:?}");
    }

    #[test]
    fn pp_token() {
        const S: &str = r#"0x3<1/a.h>1e2
    #include <1/a.h>
    #define const.member@$
    "#;

        let result = tokenize(S);

        let expected = vec![
            tok("0x3", PPKind::PPNumber, true, true),
            tok("<", PPKind::Punct, false, false),
            tok("1", PPKind::PPNumber, false, false),
            tok("/", PPKind::Punct, false, false),
            tok("a", PPKind::Ident, false, false),
            tok(".", PPKind::Punct, false, false),
            tok("h", PPKind::Ident, false, false),
            tok(">", PPKind::Punct, false, false),
            tok("1e2", PPKind::PPNumber, false, false),
            tok("#", PPKind::Punct, true, true),
            tok("include", PPKind::Ident, false, false),
            tok("<1/a.h>", PPKind::Header, false, true),
            tok("#", PPKind::Punct, true, true),
            tok("define", PPKind::Ident, false, false),
            tok("const", PPKind::Ident, false, true),
            tok(".", PPKind::Punct, false, false),
            tok("member", PPKind::Ident, false, false),
            tok("@", PPKind::Other, false, false),
            tok("$", PPKind::Ident, false, false),
        ];

        assert_eq!(result, expected, "{result:?} != {expected:?}");
    }

    #[test]
    fn pp_pluses() {
        const S: &str = r#"x+++++y"#;

        let result = tokenize(S);

        let expected = vec![
            tok("x", PPKind::Ident, true, true),
            tok("++", PPKind::Punct, false, false),
            tok("++", PPKind::Punct, false, false),
            tok("+", PPKind::Punct, false, false),
            tok("y", PPKind::Ident, false, false),
        ];

        assert_eq!(result, expected, "{result:?} != {expected:?}");
    }

    #[test]
    fn pre_c23_lexing() {
        let c11 = LangMode::new(Std::C11, false);
        let gnu11 = LangMode::new(Std::C11, true);
        let lex = |s: &str, mode: LangMode| {
            let sm = SourceManager::new();
            let src = sm.add_source(s, PathBuf::from("<test>"));
            let toks = LogicalSource::from_physical(src, sm.chars(src), mode.trigraphs())
                .tokenize(mode)?;
            promote_all(toks.into_tokens(), mode)
        };
        // no digit separators or `u8` character constants: `1'0'` is `1` and
        // `'0'`, `u8'a'` is `u8` and `'a'`
        let toks = lex("1'0' u8'a' bool _Bool typeof", c11).unwrap();
        let kinds = kinds(&toks);
        assert!(matches!(
            kinds[..2],
            [
                TokenKind::IntConst { value: 1, .. },
                TokenKind::CharConst { value: 48, .. }
            ]
        ));
        assert!(matches!(
            kinds[2..4],
            [
                TokenKind::Ident { .. },
                TokenKind::CharConst { value: 97, .. }
            ]
        ));
        assert!(matches!(
            kinds[4..],
            [
                TokenKind::Ident { .. },
                TokenKind::Kw(Kw::bool),
                TokenKind::Ident { .. }
            ]
        ));
        assert!(matches!(
            lex("typeof", gnu11).unwrap()[0].kind,
            TokenKind::Kw(Kw::_typeof)
        ));
        let err = lex("1'000", c11).unwrap_err().to_string();
        assert!(err.contains("digit separators require C23"), "{err}");
        // C23 reads `1'0` as one pp-number, leaving an unterminated `'`
        assert!(lex("1'0'", LangMode::default()).is_err());
    }

    #[test]
    fn gnu_keyword_spellings() {
        // plain `asm` only in GNU modes (c_test_files/std/c17_asm_is_an_identifier.c)
        let toks = lex_str("asm __asm __asm__ __attribute__ __attribute __typeof __typeof__");
        assert!(matches!(
            kinds(&toks)[..],
            [
                TokenKind::Kw(Kw::asm),
                TokenKind::Kw(Kw::asm),
                TokenKind::Kw(Kw::asm),
                TokenKind::Kw(Kw::attribute),
                TokenKind::Kw(Kw::attribute),
                TokenKind::Kw(Kw::_typeof),
                TokenKind::Kw(Kw::_typeof),
            ]
        ));
    }

    fn lex_str(s: &str) -> Vec<Token> {
        promote_all(tokenize(s), LangMode::default()).unwrap()
    }

    fn kinds(tokens: &[Token]) -> Vec<&TokenKind> {
        tokens.iter().map(|t| &t.kind).collect()
    }

    #[test]
    fn promote_ints() {
        let toks = lex_str(
            "0 42 1000000 1U 1l 1UL 1LL 1ull 1LLu 0777 010U 0x1F 0Xff 0xDEADBEEFuLL \
             0b1010 0B1 1'000'000 0xFF'FFu 18446744073709551615",
        );
        insta::assert_debug_snapshot!(kinds(&toks));
    }

    #[test]
    fn promote_floats() {
        let toks = lex_str(
            "1.0 .5f 5.f 3.14159 1e10 1E-10 1.5e+10L 1'000.5 \
             0x1p0 0x1P0 0x1.8p3 0x1.8p-3 0x.1p4 0x1.p4 0x1p3f 0x1.8p-3L",
        );
        insta::assert_debug_snapshot!(kinds(&toks));
    }

    #[test]
    fn imaginary_constants_take_one_i_or_j_beside_the_real_suffix() {
        for (s, want) in [
            ("2.0i", FloatSuf::Double),
            ("2.0J", FloatSuf::Double),
            ("2.0if", FloatSuf::Float),
            ("2.0Fi", FloatSuf::Float),
            ("0x1p1j", FloatSuf::Double),
            ("2e0jf", FloatSuf::Float),
        ] {
            match &lex_str(s)[0].kind {
                TokenKind::ImaginaryConst { real } => match **real {
                    TokenKind::FloatConst { value, suf } => {
                        assert_eq!((value, suf), (2.0, want), "{s}");
                    }
                    ref other => panic!("{s}: {other:?}"),
                },
                other => panic!("{s}: {other:?}"),
            }
        }
        for s in ["2.0il", "2.0Li", "2.0jL"] {
            match &lex_str(s)[0].kind {
                TokenKind::ImaginaryConst { real } => {
                    assert!(matches!(**real, TokenKind::LongDoubleConst { .. }), "{s}");
                }
                other => panic!("{s}: {other:?}"),
            }
        }
        for (s, want_val, want_suf, want_dec) in [
            ("2i", 2, IntSuf { unsigned: false, len: IntLen::Int }, true),
            ("2j", 2, IntSuf { unsigned: false, len: IntLen::Int }, true),
            ("2I", 2, IntSuf { unsigned: false, len: IntLen::Int }, true),
            (
                "2uLLj",
                2,
                IntSuf { unsigned: true, len: IntLen::LongLong },
                true,
            ),
            (
                "3uil",
                3,
                IntSuf { unsigned: true, len: IntLen::Long },
                true,
            ),
            (
                "3ilu",
                3,
                IntSuf { unsigned: true, len: IntLen::Long },
                true,
            ),
            (
                "0x10i",
                16,
                IntSuf { unsigned: false, len: IntLen::Int },
                false,
            ),
        ] {
            match &lex_str(s)[0].kind {
                TokenKind::ImaginaryConst { real } => match **real {
                    TokenKind::IntConst { value, suf, decimal } => {
                        assert_eq!((value, suf, decimal), (want_val, want_suf, want_dec), "{s}");
                    }
                    ref other => panic!("{s}: {other:?}"),
                },
                other => panic!("{s}: {other:?}"),
            }
        }
    }

    #[test]
    fn float_constants_round_once_to_their_own_type() {
        let value = |s: &str| match lex_str(s)[0].kind {
            TokenKind::FloatConst { value, .. } => value,
            ref other => panic!("{s}: {other:?}"),
        };
        // 2^-24 + 2^-60 + 1: a decimal->f64->f32 detour ties to even (1.0);
        // rounding the digits straight to f32 sees the bit above the tie
        let s = "1.0000000596046448789620666e0";
        assert_eq!(value(&format!("{s}f")), 1.0 + f64::from(f32::EPSILON));
        assert_eq!(value(s) as f32, 1.0);
        // hex: ties to even, sticky digits past the u128, subnormals, overflow
        assert_eq!(value("0x1.000001p0f"), 1.0); // exact tie -> even
        assert_eq!(value("0x1.000003p0f"), 1.0 + 2.0 * f64::from(f32::EPSILON));
        let long_tie = format!("0x1.0000010{}1p0f", "0".repeat(40));
        assert_eq!(value(&long_tie), 1.0 + f64::from(f32::EPSILON));
        assert_eq!(value("0x1p-1074"), f64::from_bits(1));
        assert_eq!(value("0x1p-1075"), 0.0); // tie -> even (zero)
        assert_eq!(value("0x1.8p-1075"), f64::from_bits(1));
        assert_eq!(value("0x1.fffffffffffffp1023"), f64::MAX);
        assert_eq!(value("0x1.fffffffffffff8p1023"), f64::INFINITY);
        assert_eq!(value("0x1p-149f"), f64::from(f32::from_bits(1)));
        assert_eq!(value("0x1.fffffep127f"), f64::from(f32::MAX));
        assert_eq!(value("0x1.ffffffp127f"), f64::INFINITY);
        assert_eq!(value("0x1p99999999999999"), f64::INFINITY);
        assert_eq!(value("0x1p-99999999999999"), 0.0);

        for (s, msg) in [
            ("1.0df", "suffix `df` is not yet supported (TBD)"),
            ("1.0DD", "suffix `DD` is not yet supported (TBD)"),
            ("1.0d", "suffix `d` is not yet supported (TBD)"),
            ("1.0di", "suffix `di` is not yet supported (TBD)"),
            ("3ii", "invalid integer constant suffix `ii`"),
            ("3ij", "invalid integer constant suffix `ij`"),
            ("3lIl", "invalid integer constant suffix `lIl`"),
            ("1.0fil", "invalid suffix `fil` on floating constant"),
            ("1.0fl", "invalid suffix `fl` on floating constant"),
            ("1.0ii", "invalid suffix `ii` on floating constant"),
            ("1e", "invalid floating constant"),
            ("0x1.8", "require a `p` exponent"),
        ] {
            let err = promote_all(tokenize(s), LangMode::default())
                .unwrap_err()
                .to_string();
            assert!(err.contains(msg), "{s}: {err}");
        }
    }

    // reference bits (sign/exponent, significand) from gcc on x86-64
    #[test]
    fn long_double_constants_round_once_to_f80() {
        for (s, sign_exp, mant) in [
            ("0.1L", 0x3FFB, 0xCCCCCCCCCCCCCCCD),
            ("2.5L", 0x4000, 0xA000000000000000),
            ("1e4932L", 0x7FFE, 0xD72CB2A95C7EF6CD),
            ("1.18973149535723176502e+4932L", 0x7FFE, 0xFFFFFFFFFFFFFFFF),
            ("1.18973149535723176509e+4932L", 0x7FFF, 0x8000000000000000),
            ("3.64519953188247460253e-4951L", 0x0000, 0x0000000000000001),
            ("1.8225997659412373012e-4951L", 0x0000, 0x0000000000000000),
            ("1.8225997659412373013e-4951L", 0x0000, 0x0000000000000001),
            ("3.3621031431120935063e-4932L", 0x0001, 0x8000000000000000),
            ("0.3333333333333333333333333L", 0x3FFD, 0xAAAAAAAAAAAAAAAB),
            ("1e-4960L", 0x0000, 0x0000000000000000),
            ("0e5L", 0x0000, 0x0000000000000000),
            ("6.02214076e23L", 0x404D, 0xFF0C2E52BE28B98C),
            (
                "1.0000000000000000000542101086242752217L",
                0x3FFF,
                0x8000000000000000,
            ),
            ("4.9406564584124654e-324L", 0x3BCC, 0xFFFFFFFFFFFFFF64),
            (
                "123456789012345678901234567890.0L",
                0x405F,
                0xC77487FB61B9F077,
            ),
            ("18446744073709551617.0L", 0x403F, 0x8000000000000000),
            ("18446744073709551618.0L", 0x403F, 0x8000000000000001),
            ("18446744073709551619.0L", 0x403F, 0x8000000000000002),
            ("55340232221128654849.0L", 0x4040, 0xC000000000000000),
            ("0x1p-16445L", 0x0000, 0x0000000000000001),
            ("0x1.fffffffffffffffep16383L", 0x7FFE, 0xFFFFFFFFFFFFFFFF),
            ("0x1.ffffffffffffffffp16383L", 0x7FFF, 0x8000000000000000),
            ("0x1.00000000000000018p0L", 0x3FFF, 0x8000000000000001),
        ] {
            match lex_str(s)[0].kind {
                TokenKind::LongDoubleConst { value, .. } => {
                    assert_eq!((value.sign_exp, value.mant), (sign_exp, mant), "{s}");
                }
                ref other => panic!("{s}: {other:?}"),
            }
        }
        let err = promote_all(tokenize("1e+L"), LangMode::default())
            .unwrap_err()
            .to_string();
        assert!(err.contains("invalid floating constant"), "{err}");
    }

    #[test]
    fn promote_chars() {
        let toks = lex_str(r#"'a' '\n' '\0' '\x41' '\'' '\102'"#);
        insta::assert_debug_snapshot!(kinds(&toks));
    }

    #[test]
    fn promote_strings() {
        let toks = lex_str(r#""ab" "a\tb" "\x41\102" "é" "\0777""#);
        insta::assert_debug_snapshot!(kinds(&toks));
    }

    #[test]
    fn string_concat() {
        // phase 6: adjacent literals merge; anything else breaks the run
        let toks = lex_str(r#""foo" "bar" 1 "a" "b" "c""#);
        assert_eq!(toks.len(), 3);
        assert!(matches!(&toks[0].kind, TokenKind::StrLit { value, .. } if value == b"foobar"));
        assert!(matches!(
            &toks[1].kind,
            TokenKind::IntConst { value: 1, .. }
        ));
        assert!(matches!(&toks[2].kind, TokenKind::StrLit { value, .. } if value == b"abc"));
    }

    /// Independently derives every order/case combination 6.4.4.1 allows, so
    /// a typo in `parse_int_suf`'s spelling table can't hide in an untested
    /// arm.
    #[test]
    fn int_suffix_combinations() {
        for u in ["u", "U"] {
            for (l, len) in [
                ("l", IntLen::Long),
                ("L", IntLen::Long),
                ("ll", IntLen::LongLong),
                ("LL", IntLen::LongLong),
            ] {
                for s in [format!("1{u}{l}"), format!("1{l}{u}")] {
                    let toks = lex_str(&s);
                    assert!(
                        matches!(
                            &toks[0].kind,
                            TokenKind::IntConst { suf: IntSuf { unsigned: true, len: l2 }, .. }
                                if *l2 == len
                        ),
                        "`{s}` should be unsigned {len:?}"
                    );
                }
            }
            // wb in every valid order/case: still rejected (TBD), not junk
            for wb in ["wb", "WB"] {
                for s in [format!("1{u}{wb}"), format!("1{wb}{u}")] {
                    assert!(
                        tokenize(&s)[0].promote(LangMode::default()).is_err(),
                        "`{s}` is TBD"
                    );
                }
            }
        }
    }

    #[test]
    fn promote_rejects_invalid() {
        for src in [
            "09",
            "0128",
            "0x",
            "0b",
            "0b2",
            "1e",
            "1e+",
            "123abc",
            "1ULLULL",
            "1lL",
            "1.0.0f",
            "1.2.3",
            "0x1.8",
            "0x1p",
            "1wb2",
            "1uwbu",
            "18446744073709551616",
            r"'\777'",
            // valid C23, but `_BitInt` is TBD — must error, not demote to int
            "1wb",
            "1uwb",
            "0x1Fwb",
        ] {
            let pp = tokenize(src);
            assert_eq!(pp.len(), 1, "{src} should be one pp-token");
            assert!(
                pp[0].promote(LangMode::default()).is_err(),
                "`{src}` should be rejected"
            );
        }
    }

    #[test]
    fn pp_ints() {
        const S: &str = r#"
0 1 42 1000000
1U 1u 1L 1l 1UL 1Lu 1LU 1uL 1LL 1ll 1ULL 1uLL 1LLu 1LLU 1llu 1llU
0 07 0777 010U 0123L 0123456701234567ULL
0x1 0X1 0xFF 0x1U 0x1u 0x1L 0x1UL 0x1LU 0x1LL 0x1ULL 0xDEADBEEFuLL 0Xabcdef
0b1 0B1 0b1010 0b1010U 0b1010UL 0b1010ULL 0b101010101
1wb 1uwb 1Uwb 1uWB 1WB 0x1Fwb 0b101uwb 123456789012345wb
1'000 1'000'000 0x1'FFFF 0b1010'1010 1'000U 1'000'000ULL 0xFF'FF'FF'FFu
1.0 1. .1 0.0 3.14159 1.0f 1.0F 1.0l 1.0L .5f 5.f 1e10 1E10 1e+10 1e-10 1.5e10 1.5e+10 1.5e-10 1.5e10f 1.5e-10L 1'000.5 1.000'001
0x1p0 0x1P0 0x1.8p3 0x1.8p+3 0x1.8p-3 0x1p3f 0x1.8p-3L 0x1FFp10 0x.1p4 0x1.p4
1.2.3 0x1.8 0x 0x1p 1e 1e+ 09 0128 1ULLULL 123abc 1.0.0f 0b 0b2 1wb2 1uwbu
"#;

        let result = tokenize(S);

        insta::assert_debug_snapshot!(result);
    }

    #[test]
    fn splice_inside_tokens_preserves_physical_spans() {
        let src_text = "in\\\nt 12\\\r\n34 a\\\n\\\nb +\\\n+ \"x\\\ny\"";
        let sm = SourceManager::new();
        let id = sm.add_source(src_text, PathBuf::from("splice.c"));
        let phys = sm.chars(id);
        let toks = LogicalSource::from_physical(id, phys, LangMode::default().trigraphs())
            .tokenize(LangMode::default())
            .unwrap()
            .into_tokens();

        let got: Vec<(&str, PPKind, String)> = toks
            .iter()
            .map(|t| {
                let raw: String = phys[t.span.start..=t.span.end].iter().collect();
                (t.text.as_str(), t.kind, raw)
            })
            .collect();

        assert_eq!(
            got,
            vec![
                ("int", PPKind::Ident, "in\\\nt".to_string()),
                ("1234", PPKind::PPNumber, "12\\\r\n34".to_string()),
                ("ab", PPKind::Ident, "a\\\n\\\nb".to_string()),
                ("++", PPKind::Punct, "+\\\n+".to_string()),
                ("\"xy\"", PPKind::StrLit, "\"x\\\ny\"".to_string()),
            ]
        );
    }

    #[test]
    fn splice_in_line_comment_and_at_eof() {
        let src_text = "// comment \\\ncontinued\nint x;\\\n";
        let sm = SourceManager::new();
        let id = sm.add_source(src_text, PathBuf::from("comment.c"));
        let toks = LogicalSource::from_physical(id, sm.chars(id), LangMode::default().trigraphs())
            .tokenize(LangMode::default())
            .unwrap()
            .into_tokens();
        assert_eq!(
            toks,
            vec![
                tok("int", PPKind::Ident, true, true),
                tok("x", PPKind::Ident, false, true),
                tok(";", PPKind::Punct, false, false),
            ]
        );
        assert_eq!(sm.line_of_start(&toks[0].span), 3);

        // Trailing backslash-CRLF is spliced out; lone trailing backslash survives.
        assert_eq!(
            tokenize("a;\\\r\n"),
            vec![
                tok("a", PPKind::Ident, true, true),
                tok(";", PPKind::Punct, false, false),
            ]
        );
        assert_eq!(
            tokenize("a\\"),
            vec![
                tok("a", PPKind::Ident, true, true),
                tok("\\", PPKind::Other, false, false),
            ]
        );
        assert!(tokenize("\\\n").is_empty());
    }

    #[test]
    fn trigraphs_replace_in_strict_c11_c17_only() {
        let texts = |s: &str, mode: LangMode| -> Vec<String> {
            let sm = SourceManager::new();
            let id = sm.add_source(s, PathBuf::from("<test>"));
            LogicalSource::from_physical(id, sm.chars(id), mode.trigraphs())
                .tokenize(mode)
                .unwrap()
                .into_tokens()
                .iter()
                .map(|t| t.text.clone())
                .collect()
        };
        let c17 = LangMode::new(Std::C17, false);
        let gnu17 = LangMode::new(Std::C17, true);
        let c23 = LangMode::new(Std::C23, false);
        // all nine replacements, also inside a string literal
        assert_eq!(
            texts("??( ??) ??' ??< ??! ??> ??- \"??=\"", c17),
            vec!["[", "]", "^", "{", "|", "}", "~", "\"#\""]
        );
        // `??/` is a backslash: at end of line it splices (phase 2),
        // even joining a line comment to the next line
        assert_eq!(texts("a??/\nbc;", c17), vec!["abc", ";"]);
        assert_eq!(
            texts("// c ??/\nint x;\nint y;", c17),
            vec!["int", "y", ";"]
        );
        assert_eq!(texts("a??/n;", c17), vec!["a", "\\", "n", ";"]);
        // non-overlapping left-to-right: `????=` keeps two `?`
        assert_eq!(texts("????=", c17), vec!["?", "?", "#"]);
        // a `??/` formed only by an earlier splice was not a trigraph
        // in phase 1, so it neither converts nor splices
        assert_eq!(texts("a??\\\n/b;", c17), vec!["a", "?", "?", "/", "b", ";"]);
        // gnu modes and C23 leave trigraphs untouched
        for mode in [gnu17, c23] {
            assert_eq!(
                texts("??<x??>", mode),
                vec!["?", "?", "<", "x", "?", "?", ">"]
            );
            assert_eq!(
                texts("a??/\nbc;", mode),
                vec!["a", "?", "?", "/", "bc", ";"]
            );
        }
    }

    #[test]
    fn crlf_spans_and_unterminated_spliced_comment() {
        let src_text = "int a;\r\nint b;\r\n";
        let sm = SourceManager::new();
        let id = sm.add_source(src_text, PathBuf::from("crlf.c"));
        let toks = LogicalSource::from_physical(id, sm.chars(id), LangMode::default().trigraphs())
            .tokenize(LangMode::default())
            .unwrap()
            .into_tokens();
        assert_eq!(sm.line_of_start(&toks[1].span), 1);
        assert_eq!(sm.line_of_start(&toks[4].span), 2);
        assert_eq!(sm.chars(id)[toks[4].span.start..=toks[4].span.end], ['b']);

        let bad = "a /\\\n* unclosed";
        let id2 = sm.add_source(bad, PathBuf::from("unclosed.c"));
        let err = LogicalSource::from_physical(id2, sm.chars(id2), LangMode::default().trigraphs())
            .tokenize(LangMode::default())
            .err()
            .expect("unterminated spliced comment must error");
        let diag = err.downcast_ref::<crate::diagnostic::Error>().unwrap();
        assert_eq!((diag.span.start, diag.span.end), (2, bad.len() - 1));
    }

    #[test]
    fn header_name_requires_same_line_and_accepts_digraph() {
        let toks = tokenize("%:include <a.h>\n#include\n\"not_header\"\n");
        assert_eq!(
            toks,
            vec![
                tok("%:", PPKind::Punct, true, true),
                tok("include", PPKind::Ident, false, false),
                tok("<a.h>", PPKind::Header, false, true),
                tok("#", PPKind::Punct, true, true),
                tok("include", PPKind::Ident, false, false),
                tok("\"not_header\"", PPKind::StrLit, true, true),
            ]
        );
    }

    #[test]
    fn lone_cr_and_unusual_endings() {
        // Lone `\r` acts as a line ending and `\\\r` splices lines (5.1.1.2p1).
        assert_eq!(
            tokenize("a\rb\\\rc"),
            vec![
                tok("a", PPKind::Ident, true, true),
                tok("bc", PPKind::Ident, true, true),
            ]
        );

        // Unterminated literals are rejected at lex time (phase 3), so
        // even pathological escaped-quote runs error in linear time;
        // recovery after invalid (but closed) escapes is preserved.
        let try_tokenize = |s: &str| {
            let sm = SourceManager::new();
            let id = sm.add_source(s, PathBuf::from("<test>"));
            LogicalSource::from_physical(id, sm.chars(id), LangMode::default().trigraphs())
                .tokenize(LangMode::default())
        };
        let many_str = format!("int {}", "\\\"".repeat(10_000));
        assert!(try_tokenize(&many_str).is_err());
        let many_chr = format!("int {}", "\\'".repeat(10_000));
        assert!(try_tokenize(&many_chr).is_err());
        for bad in ["\"unclosed", "'a", "\"\\z", "x '\\z"] {
            let err = try_tokenize(bad).err().expect("must err");
            assert!(err.to_string().contains("unterminated"), "{bad:?}: {err}");
        }
        // Closed-but-invalid escapes still decompose for recovery.
        assert!(tokenize(r#""\z""#).len() > 1);
        assert!(
            tokenize(r#""\z"ok""#)
                .iter()
                .any(|t| t.kind == PPKind::StrLit && t.text == "\"ok\"")
        );
        assert!(
            tokenize("''a'")
                .iter()
                .any(|t| t.kind == PPKind::CharConst && t.text == "'a'")
        );

        // NUL byte and trailing backslash produce `Other` and are
        // rejected cleanly during promotion.
        for bad in ["\0", "int x\\"] {
            let toks = tokenize(bad);
            assert!(
                promote_all(toks, LangMode::default()).is_err(),
                "{bad:?} must fail promote"
            );
        }
        assert!(tokenize("").is_empty());
    }

    #[test]
    fn prefixed_char_constants() {
        let lex_mode = |s: &str, mode: LangMode| {
            let sm = SourceManager::new();
            let src = sm.add_source(s, PathBuf::from("<test>"));
            let toks = LogicalSource::from_physical(src, sm.chars(src), mode.trigraphs())
                .tokenize(mode)?;
            promote_all(toks.into_tokens(), mode)
        };
        let c17 = LangMode::new(Std::C17, false);
        let c23 = LangMode::new(Std::C23, false);

        let toks = lex_mode(
            r#"L'a' L'é' L'\777' L'\xffffffff' u'a' u'é' u'\xffff' U'😀' U'\xffffffff' u8'a' u8'\xff'"#,
            c23,
        )
        .unwrap();
        let expected = [
            (97, CharEnc::Wide),
            (0xE9, CharEnc::Wide),
            (0x1FF, CharEnc::Wide),
            (-1, CharEnc::Wide),
            (97, CharEnc::Utf16),
            (0xE9, CharEnc::Utf16),
            (0xFFFF, CharEnc::Utf16),
            (0x1F600, CharEnc::Utf32),
            (-1, CharEnc::Utf32),
            (97, CharEnc::Utf8),
            (0xFF, CharEnc::Utf8),
        ];
        assert_eq!(toks.len(), expected.len());
        for (tok, (v, enc)) in toks.iter().zip(expected) {
            assert_eq!(tok.kind, TokenKind::CharConst { value: v, enc });
        }

        // UCN < 0xA0 except $, @, ` is forbidden in C17 but allowed in C23.
        assert!(lex_mode(r#"L'\u0041'"#, c17).is_err());
        assert!(lex_mode(r#"L'\u0041'"#, c23).is_ok());
        assert!(lex_mode(r#"L'\u0024'"#, c17).is_ok());

        for bad in [
            "L''",
            "u''",
            "U''",
            "u8''",
            "L'ab'",
            "u'ab'",
            "U'ab'",
            "u8'ab'",
            "u'😀'",
            r#"u'\U0001F600'"#,
            "u8'é'",
            r#"u8'\x100'"#,
            r#"u8'\400'"#,
            r#"u'\x10000'"#,
            r#"L'\x100000000'"#,
            r#"U'\x100000000'"#,
        ] {
            assert!(lex_mode(bad, c23).is_err(), "{bad} must fail");
        }
    }

    #[test]
    fn prefixed_string_literals_and_concat() {
        let lex_mode = |s: &str, mode: LangMode| {
            let sm = SourceManager::new();
            let src = sm.add_source(s, PathBuf::from("<test>"));
            let toks = LogicalSource::from_physical(src, sm.chars(src), mode.trigraphs())
                .tokenize(mode)?;
            promote_all(toks.into_tokens(), mode)
        };
        let c17 = LangMode::new(Std::C17, false);

        // UTF-8, UTF-16 (with surrogate pair for U+1F600), UTF-32, wide
        let toks = lex_mode(
            r#"u8"é" 0 u"a😀" 0 U"é😀" 0 L"\777\x12345678" 0 "\x1234" L"a" 0 "é" u"!" 0 "a" u8"b""#,
            c17,
        )
        .unwrap();
        let lits: Vec<_> = toks
            .iter()
            .filter_map(|t| match &t.kind {
                TokenKind::StrLit { value, enc } => Some((value.as_slice(), *enc)),
                _ => None,
            })
            .collect();
        assert_eq!(lits.len(), 7);
        assert_eq!(lits[0], (&[0xC3, 0xA9][..], StrEnc::Utf8));
        assert_eq!(
            lits[1],
            (&[0x61, 0x00, 0x3D, 0xD8, 0x00, 0xDE][..], StrEnc::Utf16)
        );
        assert_eq!(
            lits[2],
            (
                &[0xE9, 0x00, 0x00, 0x00, 0x00, 0xF6, 0x01, 0x00][..],
                StrEnc::Utf32
            )
        );
        assert_eq!(
            lits[3],
            (
                &[0xFF, 0x01, 0x00, 0x00, 0x78, 0x56, 0x34, 0x12][..],
                StrEnc::Wide
            )
        );
        // Mixed-prefix concatenation adopts prefix before escape decoding
        assert_eq!(
            lits[4],
            (
                &[0x34, 0x12, 0x00, 0x00, 0x61, 0x00, 0x00, 0x00][..],
                StrEnc::Wide
            )
        );
        assert_eq!(lits[5], (&[0xE9, 0x00, 0x21, 0x00][..], StrEnc::Utf16));
        assert_eq!(lits[6], (&b"ab"[..], StrEnc::Utf8));

        for bad in [
            r#"L"a" u"b""#,
            r#"u"a" U"b""#,
            r#"u8"a" L"b""#,
            r#"u8"a" u"b""#,
            r#"u8"a" U"b""#,
            r#"u"\x10000""#,
            r#"L"\x100000000""#,
            r#"U"\x100000000""#,
            r#"u8"\400""#,
            r#"u8"\x100""#,
        ] {
            assert!(lex_mode(bad, c17).is_err(), "{bad} must fail");
        }
    }
}
