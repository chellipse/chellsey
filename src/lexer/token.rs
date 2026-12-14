use anyhow::anyhow;
use std::{borrow::Cow, fmt, rc::Rc, str::FromStr as _};
use strum_macros::{AsRefStr, EnumString};

use crate::diagnostic::{Error, Span};
use crate::types::{LangMode, Std};

#[derive(Debug, Clone, PartialEq, EnumString, AsRefStr)]
#[allow(non_camel_case_types)]
pub enum Kw {
    #[strum(serialize = "_Alignas", to_string = "alignas")]
    alignas,
    #[strum(serialize = "_Alignof", to_string = "alignof")]
    alignof,
    #[strum(serialize = "__asm", serialize = "__asm__", to_string = "asm")]
    asm,
    #[strum(serialize = "__attribute", to_string = "__attribute__")]
    attribute,
    auto,
    #[strum(serialize = "_Bool", to_string = "bool")]
    bool,
    #[strum(serialize = "break")]
    _break,
    case,
    char,
    #[strum(serialize = "const")]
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
    long,
    nullptr,
    register,
    restrict,
    #[strum(serialize = "return")]
    _return,
    short,
    signed,
    sizeof,
    #[strum(serialize = "static")]
    _static,
    #[strum(serialize = "_Static_assert", to_string = "static_assert")]
    static_assert,
    #[strum(serialize = "struct")]
    _struct,
    switch,
    #[strum(serialize = "_Thread_local", to_string = "thread_local")]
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
    volatile,
    #[strum(serialize = "while")]
    _while,
    _Atomic,
    _BitInt,
    _Complex,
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
/// comparisons work. A `BitPrecise(u16)` variant slots in when `_BitInt`
/// becomes real.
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
    LongDouble,
}

/// `L`/`u`/`u8`-prefixed literals are TBD; the enum exists so adding them is
/// a variant, not a reshape.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CharEnc {
    Plain,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum StrEnc {
    Plain,
}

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
    },
    FloatConst {
        value: f64,
        suf: FloatSuf,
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
            Self::IntConst { .. } => f.write_str("an integer constant"),
            Self::FloatConst { .. } => f.write_str("a floating constant"),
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
            PPKind::CharConst => self.convert_char_const()?,
            PPKind::StrLit => self.convert_str_lit()?,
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
    /// floating constant token. `_BitInt` (`wb`) constants are rejected here
    /// until downstream types model them.
    fn convert_pp_number(&self) -> Result<TokenKind, Error> {
        match self.parse_pp_number()? {
            ParsedPPNumber::Int { value, unsigned, len: ParsedIntLen::Std(len), decimal } => {
                Ok(TokenKind::IntConst { value, suf: IntSuf { unsigned, len }, decimal })
            }
            ParsedPPNumber::Int { len: ParsedIntLen::BitInt, .. } => {
                Err(self.err("`wb` (`_BitInt`) integer constants are TBD"))
            }
            ParsedPPNumber::Float { value, suf } => Ok(TokenKind::FloatConst { value, suf }),
        }
    }

    /// Phase 4 (6.10.2p6): evaluate a pp-number in a `#if` or `#embed limit`
    /// constant expression, where every integer constant has type `intmax_t`
    /// or `uintmax_t` regardless of length suffix (including `wb`/`uwb`).
    pub(crate) fn convert_pp_int(&self) -> Result<(u64, bool), Error> {
        match self.parse_pp_number()? {
            ParsedPPNumber::Int { value, unsigned, .. } => Ok((value, unsigned)),
            ParsedPPNumber::Float { .. } => Err(self.err("floating constant in `#if` expression")),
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
        let mut value: u64 = 0;
        let mut end = 0;
        for (i, c) in s.char_indices() {
            let Some(d) = c.to_digit(radix) else { break };
            value = value
                .checked_mul(radix as u64)
                .and_then(|v| v.checked_add(d as u64))
                .ok_or_else(|| self.err("integer constant is too large"))?;
            end = i + c.len_utf8();
        }
        // an empty digit run is only valid for octal: `0` and e.g. `0U`
        // arrive here as "" after their leading `0` was taken as the prefix
        if end == 0 && radix != 8 {
            return Err(self.err("integer constant needs digits"));
        }
        let (unsigned, len) = self.parse_int_suf(&s[end..])?;
        Ok(ParsedPPNumber::Int { value, unsigned, len, decimal: radix == 10 })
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
        let suf = match suffix {
            "" => FloatSuf::Double,
            "f" | "F" => FloatSuf::Float,
            "l" | "L" => FloatSuf::LongDouble,
            _ => return Err(self.float_suffix_err(suffix)),
        };
        // `f32` is correctly rounded from the digits directly: going through
        // `f64` first could round twice
        let single = matches!(suf, FloatSuf::Float);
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
        if m == 0 {
            return Ok(0.0);
        }
        let e2 = sign * e + scale;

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

    /// The contents between the quotes. Errors on encoding prefixes (TBD).
    fn literal_body(&self, quote: char) -> Result<&str, Error> {
        let s = self.text.as_str();
        if !s.starts_with(quote) {
            return Err(self.err("encoding-prefixed literals are TBD"));
        }
        Ok(&s[1..s.len() - 1])
    }

    /// 6.4.4.4 / 6.4.5 escape decoding, shared by char constants and string
    /// literals. Numeric escapes are raw bytes; source characters and UCNs
    /// are code points (UTF-8-encoded when they land in a string).
    fn decode_escapes(&self, body: &str) -> Result<Vec<CChar>, Error> {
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
                '\'' => CChar::Byte(b'\''),
                '"' => CChar::Byte(b'"'),
                '?' => CChar::Byte(b'?'),
                '\\' => CChar::Byte(b'\\'),
                'a' => CChar::Byte(7),
                'b' => CChar::Byte(8),
                'f' => CChar::Byte(12),
                'n' => CChar::Byte(b'\n'),
                'r' => CChar::Byte(b'\r'),
                't' => CChar::Byte(b'\t'),
                'v' => CChar::Byte(11),
                'x' => {
                    let mut v: u32 = 0;
                    let mut any = false;
                    while let Some(d) = chars.peek().and_then(|c| c.to_digit(16)) {
                        chars.next();
                        any = true;
                        v = v
                            .checked_mul(16)
                            .and_then(|v| v.checked_add(d))
                            .filter(|&v| v <= 0xFF)
                            .ok_or_else(|| self.err("hex escape out of range"))?;
                    }
                    if !any {
                        return Err(self.err("`\\x` needs hex digits"));
                    }
                    CChar::Byte(v as u8)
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
                    // 6.4.3p2 excludes only surrogates and values above
                    // 0x10FFFF, which is what `from_u32` rejects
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
                    if v > 0xFF {
                        return Err(self.err("octal escape out of range"));
                    }
                    CChar::Byte(v as u8)
                }
            });
        }
        Ok(out)
    }

    /// `pub(crate)` for the `#if` evaluator's `atom()`.
    pub(crate) fn convert_char_const_value(&self) -> Result<i32, Error> {
        let body = self.literal_body('\'')?;
        let decoded = self.decode_escapes(body)?;
        let byte = |c: &CChar| -> Result<u32, Error> {
            match c {
                CChar::Byte(b) => Ok(u32::from(*b)),
                CChar::Char(c) if c.is_ascii() => Ok(*c as u32),
                // gcc packs a non-ASCII character's multibyte UTF-8 encoding into
                // the `int` (with -Wmultichar); not modelled
                CChar::Char(_) => Err(self.err("non-ASCII character constants are TBD")),
            }
        };
        // a single character is taken through `char` (signed) into `int`
        // (6.4.4.4p13); a multi-character constant packs its bytes big-endian
        // into the `int`, wrapping past four (6.4.5.5p13, gcc's definition)
        let value = match decoded.as_slice() {
            [] => return Err(self.err("empty character constant")),
            [c] => match c {
                // a numeric escape is a raw byte, taken through signed `char`
                CChar::Byte(b) => *b as i8 as i32,
                CChar::Char(_) => byte(c)? as i32,
            },
            many => {
                let mut v: u32 = 0;
                for c in many {
                    v = v.wrapping_mul(256).wrapping_add(byte(c)?);
                }
                v as i32
            }
        };
        Ok(value)
    }

    fn convert_char_const(&self) -> Result<TokenKind, Error> {
        Ok(TokenKind::CharConst { value: self.convert_char_const_value()?, enc: CharEnc::Plain })
    }

    fn convert_str_lit(&self) -> Result<TokenKind, Error> {
        let body = self.literal_body('"')?;
        let mut value = Vec::new();
        for c in self.decode_escapes(body)? {
            match c {
                CChar::Byte(b) => value.push(b),
                CChar::Char(c) => value.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes()),
            }
        }
        Ok(TokenKind::StrLit { value, enc: StrEnc::Plain })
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

enum ParsedIntLen {
    Std(IntLen),
    BitInt,
}

enum ParsedPPNumber {
    Int { value: u64, unsigned: bool, len: ParsedIntLen, decimal: bool },
    Float { value: f64, suf: FloatSuf },
}

/// One decoded element of a char constant or string literal.
enum CChar {
    /// a numeric escape — a raw byte, no encoding applied
    Byte(u8),
    /// a source character or UCN — a code point
    Char(char),
}
