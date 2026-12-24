use anyhow::anyhow;
use std::{borrow::Cow, fmt, rc::Rc, str::FromStr as _};
use strum_macros::{AsRefStr, EnumString};

use crate::diagnostic::{Error, Span, invalid_byte_value};
use crate::types::{F80, LangMode, Std};

#[derive(Debug, Clone, PartialEq, EnumString, AsRefStr)]
#[allow(non_camel_case_types)]
pub enum Kw {
    #[strum(serialize = "_Alignas", to_string = "alignas")]
    alignas,
    #[strum(
        serialize = "_Alignof",
        serialize = "__alignof",
        serialize = "__alignof__",
        to_string = "alignof"
    )]
    alignof,
    #[strum(serialize = "__asm", serialize = "__asm__", to_string = "asm")]
    asm,
    #[strum(serialize = "__attribute", to_string = "__attribute__")]
    attribute,
    auto,
    #[strum(serialize = "__auto_type")]
    gnu_auto,
    #[strum(serialize = "_Bool", to_string = "bool")]
    bool,
    #[strum(serialize = "break")]
    _break,
    case,
    char,
    #[strum(serialize = "const", serialize = "__const", serialize = "__const__")]
    _const,
    constexpr,
    #[strum(serialize = "continue")]
    _continue,
    default,
    #[strum(serialize = "do")]
    _do,
    double,
    #[strum(serialize = "else")]
    _else,
    #[strum(serialize = "enum")]
    _enum,
    #[strum(serialize = "extern")]
    _extern,
    #[strum(serialize = "__extension__")]
    extension,
    #[strum(serialize = "false")]
    _false,
    float,
    #[strum(serialize = "for")]
    _for,
    goto,
    #[strum(serialize = "if")]
    _if,
    #[strum(serialize = "__inline", serialize = "__inline__", to_string = "inline")]
    inline,
    int,
    #[strum(serialize = "__int128", serialize = "__int128__")]
    int128,
    #[strum(serialize = "__label__")]
    label,
    long,
    nullptr,
    register,
    #[strum(
        serialize = "restrict",
        serialize = "__restrict",
        serialize = "__restrict__"
    )]
    restrict,
    #[strum(serialize = "return")]
    _return,
    short,
    #[strum(serialize = "signed", serialize = "__signed", serialize = "__signed__")]
    signed,
    sizeof,
    #[strum(serialize = "static")]
    _static,
    #[strum(serialize = "_Static_assert", to_string = "static_assert")]
    static_assert,
    #[strum(serialize = "struct")]
    _struct,
    switch,
    #[strum(
        serialize = "_Thread_local",
        serialize = "__thread",
        to_string = "thread_local"
    )]
    thread_local,
    #[strum(serialize = "true")]
    _true,
    typedef,
    #[strum(serialize = "__typeof", serialize = "__typeof__", to_string = "typeof")]
    _typeof,
    typeof_unqual,
    union,
    unsigned,
    void,
    #[strum(
        serialize = "volatile",
        serialize = "__volatile",
        serialize = "__volatile__"
    )]
    volatile,
    #[strum(serialize = "while")]
    _while,
    _Atomic,
    _BitInt,
    #[strum(
        serialize = "__complex",
        serialize = "__complex__",
        to_string = "_Complex"
    )]
    _Complex,
    // GNU `__real__` / `__imag__`: the real or imaginary part of a value
    #[strum(serialize = "__real", to_string = "__real__")]
    real,
    #[strum(serialize = "__imag", to_string = "__imag__")]
    imag,
    _Decimal32,
    _Decimal64,
    _Decimal128,
    _Generic,
    _Imaginary,
    _Noreturn,
}

// The keyword `text` spells in `mode`. C23 made these spellings keywords
// (N3220 6.4.1); before it they are ordinary identifiers, except that gcc's
// GNU modes already reserve `typeof`. The `_Bool`-style spellings are
// keywords in every mode, as are the reserved GNU spellings (`__asm__`,
// `__attribute__`, `__typeof__`); plain `asm` is one in GNU modes only.
fn keyword(text: &str, mode: LangMode) -> Option<Kw> {
    if text == "asm" && !mode.gnu {
        return None;
    }
    let c23_spelling = match text {
        "alignas" | "alignof" | "bool" | "constexpr" | "false" | "nullptr" | "static_assert"
        | "thread_local" | "true" | "typeof_unqual" => true,
        "typeof" => !mode.gnu,
        _ => false,
    };
    if c23_spelling && mode.std < Std::C23 {
        return None;
    }
    Kw::from_str(text).ok()
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IntSuf {
    pub unsigned: bool,
    pub len: IntLen,
}

/// The length part of an integer-suffix (6.4.4.1) — the *minimum* type the
/// constant gets; typing may still escalate by magnitude. Ordered so rank
/// comparisons work. (`wb` constants lex as `TokenKind::BitIntConst`.)
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum IntLen {
    /// no length suffix
    Int,
    /// `l` / `L`
    Long,
    /// `ll` / `LL`
    LongLong,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FloatSuf {
    Double,
    Float,
    F32,
    F64,
    F32x,
    F128,
    F16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CharEnc {
    Plain,
    Utf8,
    Wide,
    Utf16,
    Utf32,
}

pub use crate::types::StrEnc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, EnumString, AsRefStr)]
pub enum Punct {
    #[strum(serialize = "<:", to_string = "[")]
    LBracket,
    #[strum(serialize = ":>", to_string = "]")]
    RBracket,
    #[strum(serialize = "(")]
    LParen,
    #[strum(serialize = ")")]
    RParen,
    #[strum(serialize = "<%", to_string = "{")]
    LBrace,
    #[strum(serialize = "%>", to_string = "}")]
    RBrace,
    #[strum(serialize = ".")]
    Dot,
    #[strum(serialize = "->")]
    Arrow,
    #[strum(serialize = "++")]
    PlusPlus,
    #[strum(serialize = "--")]
    MinusMinus,
    #[strum(serialize = "&")]
    Amp,
    #[strum(serialize = "*")]
    Star,
    #[strum(serialize = "+")]
    Plus,
    #[strum(serialize = "-")]
    Minus,
    #[strum(serialize = "~")]
    Tilde,
    #[strum(serialize = "!")]
    Bang,
    #[strum(serialize = "/")]
    Slash,
    #[strum(serialize = "%")]
    Percent,
    #[strum(serialize = "<<")]
    LtLt,
    #[strum(serialize = ">>")]
    GtGt,
    #[strum(serialize = "<")]
    Lt,
    #[strum(serialize = ">")]
    Gt,
    #[strum(serialize = "<=")]
    LtEq,
    #[strum(serialize = ">=")]
    GtEq,
    #[strum(serialize = "==")]
    EqEq,
    #[strum(serialize = "!=")]
    BangEq,
    #[strum(serialize = "^")]
    Caret,
    #[strum(serialize = "|")]
    Pipe,
    #[strum(serialize = "&&")]
    AmpAmp,
    #[strum(serialize = "||")]
    PipePipe,
    #[strum(serialize = "?")]
    Question,
    #[strum(serialize = ":")]
    Colon,
    #[strum(serialize = "::")]
    ColonColon,
    #[strum(serialize = ";")]
    SemiColon,
    #[strum(serialize = "...")]
    Ellipsis,
    #[strum(serialize = "=")]
    Eq,
    #[strum(serialize = "*=")]
    StarEq,
    #[strum(serialize = "/=")]
    SlashEq,
    #[strum(serialize = "%=")]
    PercentEq,
    #[strum(serialize = "+=")]
    PlusEq,
    #[strum(serialize = "-=")]
    MinusEq,
    #[strum(serialize = "<<=")]
    LtLtEq,
    #[strum(serialize = ">>=")]
    GtGtEq,
    #[strum(serialize = "&=")]
    AmpEq,
    #[strum(serialize = "^=")]
    CaretEq,
    #[strum(serialize = "|=")]
    PipeEq,
    #[strum(serialize = ",")]
    Comma,
    #[strum(serialize = "%:", to_string = "#")]
    Hash,
    #[strum(serialize = "%:%:", to_string = "##")]
    HashHash,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TokenKind {
    Kw(Kw),
    Ident {
        value: String,
    },
    IntConst {
        value: u64,
        suf: IntSuf,
        // false for octal/hex/binary, which also admit the unsigned types when
        // the value overflows the signed candidate during typing (6.4.4.1).
        decimal: bool,
        // the literal's true value does not fit in `u64`: gcc wraps it
        // modulo 2^64 (with a pedantic warning) and types the wrapped
        // value, so `value` here is the wrapped one.
        overflow: bool,
    },
    // a `wb`/`uwb`-suffixed constant (6.4.4.1); `overflow`: its value does
    // not fit in 128 bits
    BitIntConst {
        value: u128,
        unsigned: bool,
        overflow: bool,
    },
    FloatConst {
        value: f64,
        suf: FloatSuf,
    },
    // a `q`/`Q`/`f128`-suffixed floating constant: its binary128 bits
    Float128Const {
        bits: u128,
    },
    // an `f16`-suffixed floating constant: its binary16 bits
    Float16Const {
        bits: u16,
    },
    // an `l`/`L`-suffixed floating constant: no `f64` holds its value;
    // `f64x` is the same value with `_Float64x` type instead of
    // `long double`
    LongDoubleConst {
        value: F80,
        f64x: bool,
    },
    // a GNU imaginary constant (`3i`, `2.0i`, `1.5fi`, `3.0jL`): its
    // `IntConst`, `FloatConst` or `LongDoubleConst` real value times `i`
    ImaginaryConst {
        real: Box<TokenKind>,
    },
    CharConst {
        // the constant's `int` value (6.4.4.4p13): a numeric escape is taken
        // through `char` (signed here), so `'\xff'` is -1; multiple characters
        // pack big-endian instead (6.4.5.5p13), so `'ab'` is 0x6162
        value: i32,
        enc: CharEnc,
    },
    /// decoded raw bytes (escapes resolved, UCNs UTF-8-encoded), not text;
    /// NUL termination is added when the middle-end interns it
    StrLit {
        value: Vec<u8>,
        enc: StrEnc,
    },
    Punct(Punct),
}

impl fmt::Display for TokenKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Kw(kw) => write!(f, "'{}'", kw.as_ref()),
            Self::Punct(punct) => write!(f, "'{}'", punct.as_ref()),
            Self::Ident { .. } => f.write_str("an identifier"),
            Self::IntConst { .. } | Self::BitIntConst { .. } => f.write_str("an integer constant"),
            Self::FloatConst { .. }
            | Self::Float128Const { .. }
            | Self::Float16Const { .. }
            | Self::LongDoubleConst { .. }
            | Self::ImaginaryConst { .. } => f.write_str("a floating constant"),
            Self::CharConst { .. } => f.write_str("a character constant"),
            Self::StrLit { .. } => f.write_str("a string literal"),
        }
    }
}

#[derive(Clone)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
}

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Token").field(&self.kind).finish()
    }
}

// preprocessing-tokens: 3..=6

/// The macro names ineligible to re-expand a token (N3220 6.10.5.4p2, Prosser's
/// hide set). Object-like expansion adds the macro name to the token's hide set;
/// function-like expansion intersects the macro name's and closing `)`'s hide
/// sets before adding the macro name; `##` pasting intersects the two operands'
/// hide sets.
///
/// Persistent cons list without duplicates: `with` is O(1) on fresh names and
/// shares the tail; `Rc<str>` avoids copying macro-name buffers across nodes.
#[derive(Clone, Default)]
pub struct HideSet(Option<Rc<HsNode>>);

struct HsNode {
    name: Rc<str>,
    rest: Option<Rc<HsNode>>,
}

impl HideSet {
    pub fn hides(&self, name: &str) -> bool {
        let mut cur = &self.0;
        while let Some(node) = cur {
            if &*node.name == name {
                return true;
            }
            cur = &node.rest;
        }
        false
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_none()
    }

    pub fn with(&self, name: &str) -> HideSet {
        if self.hides(name) {
            return self.clone();
        }
        HideSet(Some(Rc::new(HsNode {
            name: Rc::from(name),
            rest: self.0.clone(),
        })))
    }

    /// Names present in both sets — used by function-like invocation
    /// `(HS(name) ∩ HS(rparen)) ∪ {name}` and `##` pasting `HS(lhs) ∩ HS(rhs)`.
    pub fn intersect(&self, other: &HideSet) -> HideSet {
        let mut out = None;
        let mut cur = &self.0;
        while let Some(node) = cur {
            if other.hides(&node.name) {
                out = Some(Rc::new(HsNode { name: node.name.clone(), rest: out }));
            }
            cur = &node.rest;
        }
        HideSet(out)
    }

    pub fn union(&self, other: &HideSet) -> HideSet {
        if other.is_empty() {
            return self.clone();
        }
        if self.is_empty() {
            // `other` is already duplicate-free, so reversing into a fresh list
            // avoids O(|other|^2) membership checks while keeping node order.
            let mut out = None;
            let mut cur = &other.0;
            while let Some(node) = cur {
                out = Some(Rc::new(HsNode { name: node.name.clone(), rest: out }));
                cur = &node.rest;
            }
            return HideSet(out);
        }
        let mut out = self.clone();
        let mut cur = &other.0;
        while let Some(node) = cur {
            if !out.hides(&node.name) {
                out = HideSet(Some(Rc::new(HsNode {
                    name: node.name.clone(),
                    rest: out.0,
                })));
            }
            cur = &node.rest;
        }
        out
    }
}

impl fmt::Debug for HideSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut set = f.debug_set();
        let mut cur = &self.0;
        while let Some(node) = cur {
            set.entry(&node.name);
            cur = &node.rest;
        }
        set.finish()
    }
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum PPKind {
    Header,
    Ident,
    PPNumber,
    CharConst,
    StrLit,
    Punct,
    UCN,
    Other,
}

/// `PartialEq` impl *ignores* self.span and self.hs - for testing
#[derive(Clone)]
pub struct PPToken {
    pub text: String,
    // Original source spelling when `text` was normalised (a UCN in an
    // identifier): stringification must preserve it (6.10.5.3p1) while
    // identifier comparison uses the decoded `text`. None otherwise.
    pub spelling: Option<String>,
    pub kind: PPKind,
    pub nl: bool,
    pub ws: bool,
    pub span: Span,
    pub hs: HideSet,
}

impl fmt::Debug for PPToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.hs.is_empty() {
            write!(f, "{{{}:{:?}}}", self.text, self.kind)
        } else {
            write!(f, "{{{}:{:?}:{:?}}}", self.text, self.kind, self.hs)
        }
    }
}

impl PartialEq for PPToken {
    fn eq(&self, other: &Self) -> bool {
        self.text == other.text
            && self.kind == other.kind
            && self.nl == other.nl
            && self.ws == other.ws
    }
}

impl PPToken {
    pub fn spelling_text(&self) -> &str {
        self.spelling.as_deref().unwrap_or(&self.text)
    }

    /// 6.4.6p3: canonical punctuator, mapping digraphs (`<:`, `:>`, `<%`, `%>`,
    /// `%:`, `%:%:`) to the same variant as their primary spelling.
    pub(crate) fn punct(&self) -> Option<Punct> {
        (self.kind == PPKind::Punct)
            .then(|| Punct::from_str(&self.text).expect("PPToken invariant bug"))
    }

    pub(crate) fn is_punct(&self, p: Punct) -> bool {
        self.punct() == Some(p)
    }

    pub fn promote(&self, mode: LangMode) -> Result<Token, Error> {
        let kind = match self.kind {
            PPKind::Header => return Err(self.err("unexpected header name token")),
            PPKind::Ident => match keyword(&self.text, mode) {
                Some(kw) => TokenKind::Kw(kw),
                None => TokenKind::Ident { value: self.text.clone() },
            },
            PPKind::PPNumber => self.convert_pp_number()?,
            PPKind::CharConst => self.convert_char_const(mode)?,
            PPKind::StrLit => self.convert_str_lit(mode)?,
            PPKind::Punct => TokenKind::Punct(self.punct().expect("PPToken invariant bug")),
            PPKind::UCN => {
                return Err(self.err("invalid universal character name"));
            }
            PPKind::Other => {
                return Err(self.err("unhandled preprocessing token"));
            }
        };

        Ok(Token { kind, span: self.span.clone() })
    }

    pub(crate) fn err(&self, msg: impl fmt::Display) -> Error {
        self.span.clone().into_error(anyhow!("{msg}"))
    }

    /// Phase 7 (6.4.4.1 / 6.4.4.2): promote a pp-number into an integer or
    /// floating constant token.
    fn convert_pp_number(&self) -> Result<TokenKind, Error> {
        match self.parse_pp_number()? {
            ParsedPPNumber::Int {
                value,
                unsigned,
                len: ParsedIntLen::Std(len),
                decimal,
                overflow,
            } => {
                Ok(TokenKind::IntConst { value, suf: IntSuf { unsigned, len }, decimal, overflow })
            }
            ParsedPPNumber::Int { len: ParsedIntLen::BitInt, .. } => {
                unreachable!("`wb` constants parse as `ParsedPPNumber::BitInt`")
            }
            ParsedPPNumber::BitInt { value, unsigned, overflow } => {
                Ok(TokenKind::BitIntConst { value, unsigned, overflow })
            }
            ParsedPPNumber::Float { value, suf } => Ok(TokenKind::FloatConst { value, suf }),
            ParsedPPNumber::Float128(bits) => Ok(TokenKind::Float128Const { bits }),
            ParsedPPNumber::Float16(bits) => Ok(TokenKind::Float16Const { bits }),
            ParsedPPNumber::LongDouble(value, f64x) => {
                Ok(TokenKind::LongDoubleConst { value, f64x })
            }
            ParsedPPNumber::Imaginary(real) => {
                let real = match *real {
                    ParsedPPNumber::Int {
                        value,
                        unsigned,
                        len: ParsedIntLen::Std(len),
                        decimal,
                        overflow,
                    } => TokenKind::IntConst {
                        value,
                        suf: IntSuf { unsigned, len },
                        decimal,
                        overflow,
                    },
                    ParsedPPNumber::Int { len: ParsedIntLen::BitInt, .. }
                    | ParsedPPNumber::BitInt { .. } => {
                        unreachable!("`wb` constants have no imaginary form")
                    }
                    ParsedPPNumber::Float { value, suf } => TokenKind::FloatConst { value, suf },
                    ParsedPPNumber::Float128(bits) => TokenKind::Float128Const { bits },
                    ParsedPPNumber::Float16(bits) => TokenKind::Float16Const { bits },
                    ParsedPPNumber::LongDouble(value, f64x) => {
                        TokenKind::LongDoubleConst { value, f64x }
                    }
                    ParsedPPNumber::Imaginary(_) => unreachable!("nested imaginary constant"),
                };
                Ok(TokenKind::ImaginaryConst { real: Box::new(real) })
            }
        }
    }

    /// Phase 4 (6.10.2p6): evaluate a pp-number in a `#if` or `#embed limit`
    /// constant expression, where every integer constant has type `intmax_t`
    /// or `uintmax_t` regardless of length suffix (including `wb`/`uwb`).
    pub(crate) fn convert_pp_int(&self) -> Result<(u64, bool), Error> {
        match self.parse_pp_number()? {
            ParsedPPNumber::Int { value, unsigned, .. } => Ok((value, unsigned)),
            ParsedPPNumber::BitInt { value, unsigned, .. } => Ok((value as u64, unsigned)),
            ParsedPPNumber::Float { .. }
            | ParsedPPNumber::Float128(_)
            | ParsedPPNumber::Float16(_)
            | ParsedPPNumber::LongDouble(..)
            | ParsedPPNumber::Imaginary(_) => {
                Err(self.err("floating constant in `#if` expression"))
            }
        }
    }

    /// 6.4.4.1 / 6.4.4.2: dispatch a pp-number to integer vs floating
    /// conversion by shape. Digit separators (`'`) are stripped up front.
    fn parse_pp_number(&self) -> Result<ParsedPPNumber, Error> {
        let bytes = self.text.as_bytes();
        let text: Cow<'_, str> = if bytes.contains(&b'\'') {
            let hex = self.text.starts_with("0x") || self.text.starts_with("0X");
            for (i, &byte) in bytes.iter().enumerate() {
                if byte != b'\'' {
                    continue;
                }
                let exponent = bytes[..i].iter().any(|c| {
                    if hex {
                        matches!(c, b'p' | b'P')
                    } else {
                        matches!(c, b'e' | b'E')
                    }
                });
                let digit = |c: u8| {
                    if hex && !exponent {
                        c.is_ascii_hexdigit()
                    } else {
                        c.is_ascii_digit()
                    }
                };
                if i == 0 || i + 1 == bytes.len() || !digit(bytes[i - 1]) || !digit(bytes[i + 1]) {
                    return Err(self.err("invalid digit separator"));
                }
            }
            Cow::Owned(self.text.chars().filter(|&c| c != '\'').collect())
        } else {
            Cow::Borrowed(self.text.as_str())
        };
        let t = text.as_ref();

        if let Some(rest) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
            if rest.contains(['.', 'p', 'P']) {
                self.convert_float(t, true)
            } else {
                self.convert_int(rest, 16)
            }
        } else if t.contains(['.', 'e', 'E']) {
            // checked before the octal prefix: `0.5` / `0e1` are decimal floats
            self.convert_float(t, false)
        } else if let Some(rest) = t.strip_prefix("0b").or_else(|| t.strip_prefix("0B")) {
            self.convert_int(rest, 2)
        } else if t.len() > 1 && t.starts_with('0') {
            self.convert_int(&t[1..], 8)
        } else {
            self.convert_int(t, 10)
        }
    }

    /// `s` is digits-then-suffix, radix prefix already stripped.
    fn convert_int(&self, s: &str, radix: u32) -> Result<ParsedPPNumber, Error> {
        // accumulated to 128 bits for `wb` constants; others wrap to 64
        let mut wide: u128 = 0;
        let mut wide_overflow = false;
        let mut end = 0;
        for (i, c) in s.char_indices() {
            let Some(d) = c.to_digit(radix) else { break };
            let (v, mul_overflow) = wide.overflowing_mul(u128::from(radix));
            let (v, add_overflow) = v.overflowing_add(u128::from(d));
            wide_overflow |= mul_overflow || add_overflow;
            wide = v;
            end = i + c.len_utf8();
        }
        let value = wide as u64;
        let overflow = wide_overflow || wide > u128::from(u64::MAX);
        // an empty digit run is only valid for octal: `0` and e.g. `0U`
        // arrive here as "" after their leading `0` was taken as the prefix
        if end == 0 && radix != 8 {
            return Err(self.err("integer constant needs digits"));
        }
        // GNU imaginary integer constant (`3i`, `2uLLj`, `3uil`): one `i`/`j`
        // beside the real integer suffix, without splitting `ll`/`LL`/`wb`/`WB`
        let suffix = &s[end..];
        if let Some(at) = suffix.find(['i', 'I', 'j', 'J']) {
            let b = suffix.as_bytes();
            let splits_pair = at > 0
                && at + 1 < b.len()
                && matches!(
                    (b[at - 1], b[at + 1]),
                    (b'l', b'l') | (b'L', b'L') | (b'w', b'b') | (b'W', b'B')
                );
            if !splits_pair {
                let real = format!("{}{}", &suffix[..at], &suffix[at + 1..]);
                // (gcc has no imaginary `wb` constant)
                if let Ok((unsigned, len @ ParsedIntLen::Std(_))) = self.parse_int_suf(&real) {
                    let inner = ParsedPPNumber::Int {
                        value,
                        unsigned,
                        len,
                        decimal: radix == 10,
                        overflow,
                    };
                    return Ok(ParsedPPNumber::Imaginary(Box::new(inner)));
                }
            }
        }
        match self.parse_int_suf(suffix)? {
            (unsigned, ParsedIntLen::BitInt) => {
                Ok(ParsedPPNumber::BitInt { value: wide, unsigned, overflow: wide_overflow })
            }
            (unsigned, len) => {
                Ok(ParsedPPNumber::Int { value, unsigned, len, decimal: radix == 10, overflow })
            }
        }
    }

    fn convert_float(&self, t: &str, hex: bool) -> Result<ParsedPPNumber, Error> {
        // The suffix is whatever follows the significand and the exponent
        // (a hex significand's `a`-`f` are digits; its `p` exponent is
        // mandatory, so a hex suffix can only follow that).
        let b = t.as_bytes();
        let mut end = if hex { 2 } else { 0 };
        while end < b.len()
            && (b[end] == b'.' || b[end].is_ascii_digit() || (hex && b[end].is_ascii_hexdigit()))
        {
            end += 1;
        }
        if end < b.len() && matches!((hex, b[end]), (false, b'e' | b'E') | (true, b'p' | b'P')) {
            end += 1;
            if end < b.len() && matches!(b[end], b'+' | b'-') {
                end += 1;
            }
            while end < b.len() && b[end].is_ascii_digit() {
                end += 1;
            }
        }
        let (body, suffix) = t.split_at(end);
        // a GNU imaginary constant: one `i`/`j` before or after the real
        // suffix (`1.0if`, `1.0Fi`, `1.0jl`)
        if let Some(at) = suffix.find(['i', 'I', 'j', 'J']) {
            let real = format!("{}{}", &suffix[..at], &suffix[at + 1..]);
            if matches!(
                real.as_str(),
                "" | "f"
                    | "F"
                    | "l"
                    | "L"
                    | "f32"
                    | "F32"
                    | "f64"
                    | "F64"
                    | "f32x"
                    | "F32x"
                    | "f64x"
                    | "F64x"
                    | "q"
                    | "Q"
                    | "f128"
                    | "F128"
                    | "f16"
                    | "F16"
            ) {
                let inner = self.convert_float(&format!("{body}{real}"), hex)?;
                return Ok(ParsedPPNumber::Imaginary(Box::new(inner)));
            }
        }
        let suf = match suffix {
            "" => FloatSuf::Double,
            "f" | "F" => FloatSuf::Float,
            "f32" | "F32" => FloatSuf::F32,
            "f64" | "F64" => FloatSuf::F64,
            "f32x" | "F32x" => FloatSuf::F32x,
            "f16" | "F16" => {
                let bits = if hex {
                    let (m, e2, sticky) = self.hex_float_parts(body)?;
                    crate::types::F16::round(false, m, e2, sticky).0
                } else {
                    decimal_to_f16(body).ok_or_else(|| self.err("invalid floating constant"))?
                };
                return Ok(ParsedPPNumber::Float16(bits));
            }
            "q" | "Q" | "f128" | "F128" => {
                let bits = if hex {
                    let (m, e2, sticky) = self.hex_float_parts(body)?;
                    crate::types::F128::round(false, m, e2, sticky).0
                } else {
                    decimal_to_f128(body).ok_or_else(|| self.err("invalid floating constant"))?
                };
                return Ok(ParsedPPNumber::Float128(bits));
            }
            // rounded straight from the digits to the 64-bit significand;
            // `f64x` carries `_Float64x` type at the same representation
            "l" | "L" | "f64x" | "F64x" if hex => {
                let (m, e2, sticky) = self.hex_float_parts(body)?;
                return Ok(ParsedPPNumber::LongDouble(
                    F80::round(false, m, e2, sticky),
                    suffix.len() > 1,
                ));
            }
            "l" | "L" | "f64x" | "F64x" => {
                let value =
                    decimal_to_f80(body).ok_or_else(|| self.err("invalid floating constant"))?;
                return Ok(ParsedPPNumber::LongDouble(value, suffix.len() > 1));
            }
            _ => return Err(self.float_suffix_err(suffix)),
        };
        // `f32` is correctly rounded from the digits directly: going through
        // `f64` first could round twice
        let single = matches!(suf, FloatSuf::Float | FloatSuf::F32);
        let invalid = |_| self.err("invalid floating constant");
        let value = if hex {
            self.parse_hex_float(body, single)?
        } else if single {
            body.parse::<f32>().map(f64::from).map_err(invalid)?
        } else {
            body.parse::<f64>().map_err(invalid)?
        };
        Ok(ParsedPPNumber::Float { value, suf })
    }

    // The suffixes GCC accepts beyond `f`/`l` (decimal floats, `_FloatN`,
    // `__bf16`, GNU `d`, and imaginary `i`/`j` on any real suffix) are TBD;
    // anything else is malformed.
    fn float_suffix_err(&self, suffix: &str) -> Error {
        const EXTRA: [&str; 24] = [
            "d", "D", "df", "DF", "dd", "DD", "dl", "DL", "f16", "F16", "f32", "F32", "f64", "F64",
            "f128", "F128", "f32x", "F32x", "f64x", "F64x", "f128x", "F128x", "bf16", "BF16",
        ];
        let real: String = suffix
            .chars()
            .filter(|c| !matches!(c, 'i' | 'I' | 'j' | 'J'))
            .collect();
        let known = |s: &str| EXTRA.contains(&s) || matches!(s, "" | "f" | "F" | "l" | "L");
        let accepted = if real.len() + 1 == suffix.len() {
            known(&real)
        } else {
            real.len() == suffix.len() && EXTRA.contains(&suffix)
        };
        if accepted {
            self.err(format!(
                "floating constant suffix `{suffix}` is not yet supported (TBD)"
            ))
        } else {
            self.err(format!("invalid suffix `{suffix}` on floating constant"))
        }
    }

    /// `0x h.h p±d` (6.4.4.2), rounded once, to nearest-even, straight to
    /// `f32` (`single`) or `f64` — subnormals and overflow included. The
    /// significand accumulates exactly in a u128; digits past its ~120 bits
    /// survive as a sticky bit, all rounding needs of them.
    fn parse_hex_float(&self, s: &str, single: bool) -> Result<f64, Error> {
        let (m, e2, sticky) = self.hex_float_parts(s)?;
        if m == 0 {
            return Ok(0.0);
        }

        // Round to `p` significant bits, or to the subnormal quantum
        // 2^(emin-p+1) below the normal range.
        let (p, emin, emax) = if single {
            (24, -126, 127)
        } else {
            (53, -1022, 1023)
        };
        let top = e2 + i64::from(128 - m.leading_zeros()) - 1; // leading bit's exponent
        let q = (top - p + 1).max(emin - p + 1); // the result's quantum exponent
        let shift = q - e2;
        let r = if shift <= 0 {
            m << -shift // exact: at most `p` bits
        } else if shift > 128 {
            0 // below half the quantum
        } else {
            let kept = m.checked_shr(shift as u32).unwrap_or(0);
            let rem = m & (u128::MAX >> (128 - shift));
            let half = 1u128 << (shift - 1);
            let up = rem > half || (rem == half && (sticky || kept & 1 == 1));
            kept + u128::from(up)
        };
        if r == 0 {
            return Ok(0.0);
        }
        if q + i64::from(128 - r.leading_zeros()) - 1 > emax {
            return Ok(f64::INFINITY);
        }
        // r <= 2^p and q >= -1074, so both factors and the product are exact
        let pow2 = if q >= -1022 {
            f64::from_bits(((q + 1023) as u64) << 52)
        } else {
            f64::from_bits(1u64 << (q + 1074))
        };
        Ok(r as f64 * pow2)
    }

    /// The exact value of `0x h.h p±d` as `(m + sticky) · 2^e2`: the
    /// significand accumulates in a u128, digits past its ~120 bits survive as
    /// the sticky bit (all rounding needs of them); `m` is 0 for a zero.
    fn hex_float_parts(&self, s: &str) -> Result<(u128, i64, bool), Error> {
        let s = &s[2..]; // the 0x prefix
        let (mant, exp) = s
            .split_once(['p', 'P'])
            .ok_or_else(|| self.err("hexadecimal floating constants require a `p` exponent"))?;
        let (int_part, frac_part) = mant.split_once('.').unwrap_or((mant, ""));
        if int_part.is_empty() && frac_part.is_empty() {
            return Err(self.err("hexadecimal floating constant needs mantissa digits"));
        }

        // value = (m + sticky) * 2^scale, `sticky` standing for nonzero
        // digits below m's last bit
        let mut m: u128 = 0;
        let mut scale: i64 = 0;
        let mut sticky = false;
        for (c, frac) in int_part
            .chars()
            .zip(std::iter::repeat(false))
            .chain(frac_part.chars().zip(std::iter::repeat(true)))
        {
            let d = c
                .to_digit(16)
                .ok_or_else(|| self.err(format!("invalid hex digit `{c}`")))?
                as u128;
            if m >> 120 != 0 {
                sticky |= d != 0;
                if !frac {
                    scale += 4;
                }
            } else {
                m = m * 16 + d;
                if frac {
                    scale -= 4;
                }
            }
        }

        let (sign, digits) = match exp.as_bytes().first() {
            Some(b'+') => (1i64, &exp[1..]),
            Some(b'-') => (-1, &exp[1..]),
            _ => (1, exp),
        };
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return Err(self.err("invalid exponent in hexadecimal floating constant"));
        }
        // past ±2^20 every result is 0 or infinity anyway
        let e = digits
            .bytes()
            .fold(0i64, |e, b| (e * 10 + i64::from(b - b'0')).min(1 << 20));
        Ok((m, sign * e + scale, sticky))
    }

    /// Split a character constant token into its encoding prefix and body.
    fn char_const_parts(&self, mode: LangMode) -> Result<(CharEnc, &str), Error> {
        let s = self.text.as_str();
        let (enc, prefix_len) = if s.starts_with("u8'") {
            if mode.std < Std::C23 {
                return Err(self.err("UTF-8 character constants require C23"));
            }
            (CharEnc::Utf8, 2)
        } else if s.starts_with("L'") {
            (CharEnc::Wide, 1)
        } else if s.starts_with("u'") {
            (CharEnc::Utf16, 1)
        } else if s.starts_with("U'") {
            (CharEnc::Utf32, 1)
        } else {
            (CharEnc::Plain, 0)
        };
        Ok((enc, &s[prefix_len + 1..s.len() - 1]))
    }

    /// Split a string literal token into its encoding prefix and body.
    pub(crate) fn str_lit_parts(&self) -> (StrEnc, &str) {
        let s = self.text.as_str();
        let (enc, prefix_len) = if s.starts_with("u8\"") {
            (StrEnc::Utf8, 2)
        } else if s.starts_with("L\"") {
            (StrEnc::Wide, 1)
        } else if s.starts_with("u\"") {
            (StrEnc::Utf16, 1)
        } else if s.starts_with("U\"") {
            (StrEnc::Utf32, 1)
        } else {
            (StrEnc::Plain, 0)
        };
        (enc, &s[prefix_len + 1..s.len() - 1])
    }

    /// Decode this string literal token's escapes and source characters into
    /// `out` using `enc` (which may come from an adjacent prefixed token in
    /// phase 6 concatenation, C17 6.4.5p5).
    pub(crate) fn encode_str_lit(
        &self,
        enc: StrEnc,
        mode: LangMode,
        out: &mut Vec<u8>,
    ) -> Result<(), Error> {
        let (_, body) = self.str_lit_parts();
        let max_escape = match enc {
            StrEnc::Plain | StrEnc::Utf8 => 0xFF,
            StrEnc::Utf16 => 0xFFFF,
            StrEnc::Wide | StrEnc::Utf32 => 0xFFFF_FFFF,
        };
        for c in self.decode_escapes(body, max_escape, mode)? {
            match (enc, c) {
                (StrEnc::Plain | StrEnc::Utf8, CChar::Unit(u)) => out.push(u as u8),
                (StrEnc::Plain | StrEnc::Utf8, CChar::Char(ch)) => {
                    // A marker char stands for one raw source byte that
                    // was not valid UTF-8; emit that byte itself.
                    if let Some(b) = invalid_byte_value(ch) {
                        out.push(b);
                    } else {
                        out.extend_from_slice(ch.encode_utf8(&mut [0; 4]).as_bytes());
                    }
                }
                (StrEnc::Utf16, CChar::Unit(u)) => {
                    out.extend_from_slice(&(u as u16).to_le_bytes());
                }
                (StrEnc::Utf16, CChar::Char(ch)) => {
                    let mut buf = [0u16; 2];
                    for unit in ch.encode_utf16(&mut buf) {
                        out.extend_from_slice(&unit.to_le_bytes());
                    }
                }
                (StrEnc::Wide | StrEnc::Utf32, CChar::Unit(u)) => {
                    out.extend_from_slice(&u.to_le_bytes());
                }
                (StrEnc::Wide | StrEnc::Utf32, CChar::Char(ch)) => {
                    out.extend_from_slice(&(ch as u32).to_le_bytes());
                }
            }
        }
        Ok(())
    }

    /// 6.4.4.4 / 6.4.5 escape decoding, shared by char constants and string
    /// literals. Numeric escapes are raw code units bounded by `max_escape`;
    /// source characters and UCNs are Unicode scalar values.
    fn decode_escapes(
        &self,
        body: &str,
        max_escape: u32,
        mode: LangMode,
    ) -> Result<Vec<CChar>, Error> {
        let mut out = Vec::new();
        let mut chars = body.chars().peekable();
        while let Some(c) = chars.next() {
            if c != '\\' {
                out.push(CChar::Char(c));
                continue;
            }
            let e = chars
                .next()
                .ok_or_else(|| self.err("lone `\\` in literal"))?;
            out.push(match e {
                '\'' => CChar::Unit(u32::from(b'\'')),
                '"' => CChar::Unit(u32::from(b'"')),
                '?' => CChar::Unit(u32::from(b'?')),
                '\\' => CChar::Unit(u32::from(b'\\')),
                'a' => CChar::Unit(7),
                'b' => CChar::Unit(8),
                'f' => CChar::Unit(12),
                'n' => CChar::Unit(u32::from(b'\n')),
                'r' => CChar::Unit(u32::from(b'\r')),
                't' => CChar::Unit(u32::from(b'\t')),
                'v' => CChar::Unit(11),
                'x' => {
                    let mut v: u32 = 0;
                    let mut any = false;
                    while let Some(d) = chars.peek().and_then(|c| c.to_digit(16)) {
                        chars.next();
                        any = true;
                        v = v
                            .checked_mul(16)
                            .and_then(|v| v.checked_add(d))
                            .filter(|&v| v <= max_escape)
                            .ok_or_else(|| self.err("hex escape out of range"))?;
                    }
                    if !any {
                        return Err(self.err("`\\x` needs hex digits"));
                    }
                    CChar::Unit(v)
                }
                'u' | 'U' => {
                    let mut v: u32 = 0;
                    for _ in 0..if e == 'u' { 4 } else { 8 } {
                        let d = chars
                            .next()
                            .and_then(|c| c.to_digit(16))
                            .ok_or_else(|| self.err("truncated universal character name"))?;
                        v = v.wrapping_mul(16).wrapping_add(d);
                    }
                    // C17 6.4.3p2 also forbids < 0xA0 except `$`, `@`, `` ` ``;
                    // C23 (N2836) lifts that restriction inside literals.
                    if mode.std < Std::C23 && v < 0xA0 && !matches!(v, 0x24 | 0x40 | 0x60) {
                        return Err(self.err("invalid universal character name"));
                    }
                    CChar::Char(
                        char::from_u32(v)
                            .ok_or_else(|| self.err("invalid universal character name"))?,
                    )
                }
                o => {
                    let Some(mut v) = o.to_digit(8) else {
                        return Err(self.err(format!("unknown escape `\\{o}`")));
                    };
                    // at most 3 octal digits: `\0001` is `\000` then `1`
                    for _ in 0..2 {
                        let Some(d) = chars.peek().and_then(|c| c.to_digit(8)) else {
                            break;
                        };
                        chars.next();
                        v = v * 8 + d;
                    }
                    if v > max_escape {
                        return Err(self.err("octal escape out of range"));
                    }
                    CChar::Unit(v)
                }
            });
        }
        Ok(out)
    }

    /// `pub(crate)` for the `#if` evaluator's `atom()`.
    pub(crate) fn convert_char_const_value(&self, mode: LangMode) -> Result<(i32, CharEnc), Error> {
        let (enc, body) = self.char_const_parts(mode)?;
        let max_escape = match enc {
            CharEnc::Plain | CharEnc::Utf8 => 0xFF,
            CharEnc::Utf16 => 0xFFFF,
            CharEnc::Wide | CharEnc::Utf32 => 0xFFFF_FFFF,
        };
        let decoded = self.decode_escapes(body, max_escape, mode)?;
        if decoded.is_empty() {
            return Err(self.err("empty character constant"));
        }
        if enc == CharEnc::Plain {
            // Encode each character to its execution-charset (UTF-8) byte(s):
            // a single byte is taken through `char` (signed) into `int`
            // (6.4.4.4p13), while multiple bytes pack big-endian into `int`,
            // wrapping past four (gcc's implementation-defined rule).
            let mut bytes = Vec::with_capacity(decoded.len());
            let mut buf = [0u8; 4];
            for c in &decoded {
                match c {
                    CChar::Unit(u) => bytes.push(*u as u8),
                    CChar::Char(ch) => {
                        if let Some(b) = invalid_byte_value(*ch) {
                            bytes.push(b);
                        } else {
                            bytes.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                        }
                    }
                }
            }
            let value = match bytes.as_slice() {
                [b] => *b as i8 as i32,
                many => many
                    .iter()
                    .fold(0u32, |v, &b| v.wrapping_mul(256).wrapping_add(b as u32))
                    as i32,
            };
            return Ok((value, CharEnc::Plain));
        }
        let [only] = decoded.as_slice() else {
            return Err(self.err("multi-character literal cannot have an encoding prefix"));
        };
        let value = match (enc, only) {
            (CharEnc::Utf8, CChar::Unit(u)) => *u as i32,
            (CharEnc::Utf8, CChar::Char(c)) if (*c as u32) <= 0x7F => *c as i32,
            (CharEnc::Utf8, CChar::Char(_)) => {
                return Err(self.err("character not encodable in a single UTF-8 code unit"));
            }
            (CharEnc::Utf16, CChar::Unit(u)) => *u as i32,
            (CharEnc::Utf16, CChar::Char(c)) if (*c as u32) <= 0xFFFF => *c as i32,
            (CharEnc::Utf16, CChar::Char(_)) => {
                return Err(self.err("character not encodable in a single UTF-16 code unit"));
            }
            (CharEnc::Wide | CharEnc::Utf32, CChar::Unit(u)) => *u as i32,
            (CharEnc::Wide | CharEnc::Utf32, CChar::Char(c)) => *c as u32 as i32,
            (CharEnc::Plain, _) => unreachable!(),
        };
        Ok((value, enc))
    }

    fn convert_char_const(&self, mode: LangMode) -> Result<TokenKind, Error> {
        let (value, enc) = self.convert_char_const_value(mode)?;
        Ok(TokenKind::CharConst { value, enc })
    }

    fn convert_str_lit(&self, mode: LangMode) -> Result<TokenKind, Error> {
        let (enc, _) = self.str_lit_parts();
        let mut value = Vec::new();
        self.encode_str_lit(enc, mode, &mut value)?;
        Ok(TokenKind::StrLit { value, enc })
    }

    /// Integer-suffix per 6.4.4.1: at most one `u`/`U` and one length
    /// suffix, in either order. The valid spellings are enumerated raw —
    /// the doubled spellings are same-case only (`ll`/`LL`, never `lL`),
    /// which bounds the table, and mixed case then falls out as invalid
    /// with no casing logic at all.
    #[rustfmt::skip]
    fn parse_int_suf(&self, s: &str) -> Result<(bool, ParsedIntLen), Error> {
        Ok(match s {
            ""                                                            => (false, ParsedIntLen::Std(IntLen::Int)),
            "u" | "U"                                                     => (true,  ParsedIntLen::Std(IntLen::Int)),
            "l" | "L"                                                     => (false, ParsedIntLen::Std(IntLen::Long)),
            "ul" | "uL" | "Ul" | "UL" | "lu" | "lU" | "Lu" | "LU"         => (true,  ParsedIntLen::Std(IntLen::Long)),
            "ll" | "LL"                                                   => (false, ParsedIntLen::Std(IntLen::LongLong)),
            "ull" | "uLL" | "Ull" | "ULL" | "llu" | "llU" | "LLu" | "LLU" => (true,  ParsedIntLen::Std(IntLen::LongLong)),
            "wb" | "WB"                                                   => (false, ParsedIntLen::BitInt),
            "uwb" | "uWB" | "Uwb" | "UWB" | "wbu" | "wbU" | "WBu" | "WBU" => (true,  ParsedIntLen::BitInt),
            _ => return Err(self.err(format!("invalid integer constant suffix `{s}`"))),
        })
    }
}

/// A decimal floating constant's digits (`d.d e±d`, already split from its
/// suffix) correctly rounded to `f80`: the value `D · 10^E` becomes an exact
/// ratio of big integers, scaled by a power of two so the integer quotient
/// carries a few bits past the 64-bit significand, with the remainder as the
/// sticky bit; `F80::round` rounds that once. `None` if malformed.
fn decimal_to_f80(s: &str) -> Option<F80> {
    let (mant, exp) = match s.split_once(['e', 'E']) {
        Some((m, e)) => (m, Some(e)),
        None => (s, None),
    };
    let (int_part, frac_part) = mant.split_once('.').unwrap_or((mant, ""));
    let all_digits = |p: &str| p.bytes().all(|b| b.is_ascii_digit());
    if (int_part.is_empty() && frac_part.is_empty())
        || !all_digits(int_part)
        || !all_digits(frac_part)
    {
        return None;
    }
    let mut e10: i64 = match exp {
        None => 0,
        Some(e) => {
            let (neg, digits) = match e.as_bytes().first() {
                Some(b'+') => (false, &e[1..]),
                Some(b'-') => (true, &e[1..]),
                _ => (false, e),
            };
            if digits.is_empty() || !all_digits(digits) {
                return None;
            }
            // past ±2^20 (beyond any digit count) the result is 0 or infinity
            let e = digits
                .bytes()
                .fold(0i64, |e, b| (e * 10 + i64::from(b - b'0')).min(1 << 20));
            if neg { -e } else { e }
        }
    };
    e10 -= frac_part.len() as i64;
    let digits = int_part.bytes().chain(frac_part.bytes());
    let digits: Vec<u8> = digits
        .skip_while(|&b| b == b'0')
        .map(|b| b - b'0')
        .collect();
    if digits.is_empty() {
        return Some(F80::round(false, 0, 0, false));
    }
    // |value| lies in [10^(n+E-1), 10^(n+E)); f80 spans about 10^±4951
    let magnitude = digits.len() as i64 + e10;
    if magnitude > 5000 {
        return Some(F80::round(false, 1, 1 << 20, false)); // infinity
    }
    if magnitude < -5000 {
        return Some(F80::round(false, 0, 0, false));
    }
    let mut num = Big::from_u32(0);
    for &d in &digits {
        num.mul_add(10, u32::from(d));
    }
    let mut den = Big::from_u32(1);
    let scale = if e10 >= 0 { &mut num } else { &mut den };
    for _ in 0..e10.unsigned_abs() {
        scale.mul_add(10, 0);
    }
    // aim the quotient at 67..68 bits: 64 to keep and guard bits, with the
    // remainder below them sticky
    let shift = 67 - (num.bits() as i64 - den.bits() as i64);
    if shift > 0 {
        num.shl(shift as usize);
    } else {
        den.shl(shift.unsigned_abs() as usize);
    }
    let (q, rem_zero) = num.div_small_quotient(&den);
    Some(F80::round(false, q, -shift, !rem_zero))
}

fn decimal_to_f16(s: &str) -> Option<u16> {
    let (mant, exp) = match s.split_once(['e', 'E']) {
        Some((m, e)) => (m, Some(e)),
        None => (s, None),
    };
    let (int_part, frac_part) = mant.split_once('.').unwrap_or((mant, ""));
    let all_digits = |p: &str| p.bytes().all(|b| b.is_ascii_digit());
    if (int_part.is_empty() && frac_part.is_empty())
        || !all_digits(int_part)
        || !all_digits(frac_part)
    {
        return None;
    }
    let mut e10: i64 = match exp {
        None => 0,
        Some(e) => {
            let (neg, digits) = match e.as_bytes().first() {
                Some(b'+') => (false, &e[1..]),
                Some(b'-') => (true, &e[1..]),
                _ => (false, e),
            };
            if digits.is_empty() || !all_digits(digits) {
                return None;
            }
            let e = digits
                .bytes()
                .fold(0i64, |e, b| (e * 10 + i64::from(b - b'0')).min(1 << 20));
            if neg { -e } else { e }
        }
    };
    e10 -= frac_part.len() as i64;
    let digits: Vec<u8> = int_part
        .bytes()
        .chain(frac_part.bytes())
        .skip_while(|&b| b == b'0')
        .map(|b| b - b'0')
        .collect();
    if digits.is_empty() {
        return Some(crate::types::F16::round(false, 0, 0, false).0);
    }
    let magnitude = digits.len() as i64 + e10;
    if magnitude > 100 {
        return Some(crate::types::F16::round(false, 1, 1 << 20, false).0);
    }
    if magnitude < -100 {
        return Some(crate::types::F16::round(false, 0, 0, false).0);
    }
    let mut num = Big::from_u32(0);
    for &d in &digits {
        num.mul_add(10, u32::from(d));
    }
    let mut den = Big::from_u32(1);
    let scale = if e10 >= 0 { &mut num } else { &mut den };
    for _ in 0..e10.unsigned_abs() {
        scale.mul_add(10, 0);
    }
    // aim the quotient at 13..14 bits: 11 to keep, guard bits, and the
    // remainder below them sticky
    let shift = 13 - (num.bits() as i64 - den.bits() as i64);
    if shift > 0 {
        num.shl(shift as usize);
    } else {
        den.shl(shift.unsigned_abs() as usize);
    }
    let (q, rem_zero) = num.div_small_quotient(&den);
    Some(crate::types::F16::round(false, q, -shift, !rem_zero).0)
}

fn decimal_to_f128(s: &str) -> Option<u128> {
    let (mant, exp) = match s.split_once(['e', 'E']) {
        Some((m, e)) => (m, Some(e)),
        None => (s, None),
    };
    let (int_part, frac_part) = mant.split_once('.').unwrap_or((mant, ""));
    let all_digits = |p: &str| p.bytes().all(|b| b.is_ascii_digit());
    if (int_part.is_empty() && frac_part.is_empty())
        || !all_digits(int_part)
        || !all_digits(frac_part)
    {
        return None;
    }
    let mut e10: i64 = match exp {
        None => 0,
        Some(e) => {
            let (neg, digits) = match e.as_bytes().first() {
                Some(b'+') => (false, &e[1..]),
                Some(b'-') => (true, &e[1..]),
                _ => (false, e),
            };
            if digits.is_empty() || !all_digits(digits) {
                return None;
            }
            let e = digits
                .bytes()
                .fold(0i64, |e, b| (e * 10 + i64::from(b - b'0')).min(1 << 20));
            if neg { -e } else { e }
        }
    };
    e10 -= frac_part.len() as i64;
    let digits: Vec<u8> = int_part
        .bytes()
        .chain(frac_part.bytes())
        .skip_while(|&b| b == b'0')
        .map(|b| b - b'0')
        .collect();
    if digits.is_empty() {
        return Some(crate::types::F128::round(false, 0, 0, false).0);
    }
    let magnitude = digits.len() as i64 + e10;
    if magnitude > 5000 {
        return Some(crate::types::F128::round(false, 1, 1 << 20, false).0);
    }
    if magnitude < -5000 {
        return Some(crate::types::F128::round(false, 0, 0, false).0);
    }
    let mut num = Big::from_u32(0);
    for &d in &digits {
        num.mul_add(10, u32::from(d));
    }
    let mut den = Big::from_u32(1);
    let scale = if e10 >= 0 { &mut num } else { &mut den };
    for _ in 0..e10.unsigned_abs() {
        scale.mul_add(10, 0);
    }
    // aim the quotient at 116..117 bits: 113 to keep, guard bits, and the
    // remainder below them sticky
    let shift = 116 - (num.bits() as i64 - den.bits() as i64);
    if shift > 0 {
        num.shl(shift as usize);
    } else {
        den.shl(shift.unsigned_abs() as usize);
    }
    let (q, rem_zero) = num.div_small_quotient(&den);
    Some(crate::types::F128::round(false, q, -shift, !rem_zero).0)
}

// A little-endian base-2^32 natural number: just what `decimal_to_f80` needs.
struct Big(Vec<u32>);

impl Big {
    fn from_u32(v: u32) -> Self {
        Self(vec![v])
    }

    // self = self * m + a
    fn mul_add(&mut self, m: u32, a: u32) {
        let mut carry = u64::from(a);
        for limb in &mut self.0 {
            let t = u64::from(*limb) * u64::from(m) + carry;
            *limb = t as u32;
            carry = t >> 32;
        }
        if carry != 0 {
            self.0.push(carry as u32);
        }
    }

    fn trim(&mut self) {
        while self.0.len() > 1 && self.0.last() == Some(&0) {
            self.0.pop();
        }
    }

    fn bits(&self) -> usize {
        let top = self.0.iter().rposition(|&l| l != 0);
        top.map_or(0, |i| i * 32 + 32 - self.0[i].leading_zeros() as usize)
    }

    fn shl(&mut self, n: usize) {
        let (limbs, bits) = (n / 32, n % 32);
        let mut out = vec![0u32; limbs];
        let mut carry = 0u32;
        for &l in &self.0 {
            out.push(if bits == 0 { l } else { (l << bits) | carry });
            carry = if bits == 0 { 0 } else { l >> (32 - bits) };
        }
        out.push(carry);
        self.0 = out;
        self.trim();
    }

    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        let (a, b) = (self.bits(), other.bits());
        if a != b {
            return a.cmp(&b);
        }
        for i in (0..self.0.len().max(other.0.len())).rev() {
            let (x, y) = (self.0.get(i).unwrap_or(&0), other.0.get(i).unwrap_or(&0));
            if x != y {
                return x.cmp(y);
            }
        }
        std::cmp::Ordering::Equal
    }

    // self -= other, given self >= other
    fn sub(&mut self, other: &Self) {
        let mut borrow = 0i64;
        for i in 0..self.0.len() {
            let t = i64::from(self.0[i]) - i64::from(*other.0.get(i).unwrap_or(&0)) - borrow;
            self.0[i] = t as u32;
            borrow = i64::from(t < 0);
        }
        self.trim();
    }

    // The quotient `self / den` — under 2^72 by the caller's scaling — by
    // restoring binary long division, and whether it was exact.
    fn div_small_quotient(mut self, den: &Self) -> (u128, bool) {
        let mut q = 0u128;
        // 120 bits covers the binary128 aim (116) as well as f80's (67):
        // higher iterations simply never subtract for the narrower aim.
        for i in (0..120).rev() {
            let mut d = Self(den.0.clone());
            d.shl(i);
            if self.cmp(&d) != std::cmp::Ordering::Less {
                self.sub(&d);
                q |= 1 << i;
            }
        }
        (q, self.bits() == 0)
    }
}

enum ParsedIntLen {
    Std(IntLen),
    BitInt,
}

enum ParsedPPNumber {
    Int {
        value: u64,
        unsigned: bool,
        len: ParsedIntLen,
        decimal: bool,
        overflow: bool,
    },
    BitInt {
        value: u128,
        unsigned: bool,
        overflow: bool,
    },
    Float {
        value: f64,
        suf: FloatSuf,
    },
    Float128(u128),
    Float16(u16),
    LongDouble(F80, bool),
    Imaginary(Box<ParsedPPNumber>),
}

/// One decoded element of a char constant or string literal.
enum CChar {
    Unit(u32),
    Char(char),
}
