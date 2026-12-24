//! Cross-stage shared types: namespace-typed ids and tables, the machine-type
//! lattice, and the operator vocabulary. Sema, HIR, the BB-form IR, and
//! (later) the value graph share these definitions so no second stage
//! re-declares them; everything *stage-shaped* stays in its stage's module.
//! The frontend stages also share the language mode, which stops at sema.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::hash::{BuildHasherDefault, Hash, Hasher};
use std::marker::PhantomData;
use std::ops::{Index, IndexMut};
use std::str::FromStr;

use crate::diagnostic::Span;

/// A dense index into an `IdTable` or `IdMap`. Each name space defines its own
/// newtype so an id from one name space cannot index another's table.
pub trait Id: Copy + Eq + Hash {
    fn from_index(index: usize) -> Self;
    fn index(self) -> usize;
}

/// An ordinary-namespace declaration identity (N3220 6.2.3): functions,
/// parameters, and local objects (and later globals, typedefs, enum constants).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DeclId(u32);

/// A storage-bearing object identity (defined function parameters and local
/// variables). Distinct from `DeclId` so functions and prototype-only
/// parameters cannot name storage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ObjId(u32);

/// A file-scope function entity identity: compatible redeclarations denote one
/// entity (N3220 6.2.7p4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FuncId(u32);

/// A static-storage object or string-literal identity across a translation
/// unit (globals, static locals, extern objects, string literals).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GlobalId(u32);

/// A `goto` label, `L{n}` — the label name space (N3220 6.2.3, 6.2.1p3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LabelId(pub u32);

/// An iteration statement (`while`, `do-while`, `for`) identity within a
/// function: the target of `continue` and loop `break` (N3220 6.8.6.2, 6.8.6.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LoopId(u32);

/// A `switch` statement identity within a function: the target of switch
/// `break` (N3220 6.8.4.2, 6.8.6.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SwitchId(u32);

impl Id for DeclId {
    fn from_index(index: usize) -> Self {
        Self(u32::try_from(index).expect("declaration table exceeded u32::MAX"))
    }

    fn index(self) -> usize {
        self.0 as usize
    }
}

impl Id for ObjId {
    fn from_index(index: usize) -> Self {
        Self(u32::try_from(index).expect("object table exceeded u32::MAX"))
    }

    fn index(self) -> usize {
        self.0 as usize
    }
}

impl Id for FuncId {
    fn from_index(index: usize) -> Self {
        Self(u32::try_from(index).expect("function table exceeded u32::MAX"))
    }

    fn index(self) -> usize {
        self.0 as usize
    }
}

impl Id for GlobalId {
    fn from_index(index: usize) -> Self {
        Self(u32::try_from(index).expect("global table exceeded u32::MAX"))
    }

    fn index(self) -> usize {
        self.0 as usize
    }
}

impl Id for LabelId {
    fn from_index(index: usize) -> Self {
        Self(u32::try_from(index).expect("label table exceeded u32::MAX"))
    }

    fn index(self) -> usize {
        self.0 as usize
    }
}

impl Id for LoopId {
    fn from_index(index: usize) -> Self {
        Self(u32::try_from(index).expect("loop table exceeded u32::MAX"))
    }

    fn index(self) -> usize {
        self.0 as usize
    }
}

impl Id for SwitchId {
    fn from_index(index: usize) -> Self {
        Self(u32::try_from(index).expect("switch table exceeded u32::MAX"))
    }

    fn index(self) -> usize {
        self.0 as usize
    }
}

/// A dense entity table indexed by a namespace-typed `Id`. Indexing with an id
/// from any other name space fails to compile.
#[derive(PartialEq, Eq)]
pub struct IdTable<K, V> {
    entries: Vec<V>,
    _key: PhantomData<fn(K) -> K>,
}

impl<K: Id, V> IdTable<K, V> {
    pub fn new() -> Self {
        Self { entries: Vec::new(), _key: PhantomData }
    }

    pub fn next_id(&self) -> K {
        K::from_index(self.entries.len())
    }

    pub fn push(&mut self, value: V) -> K {
        let id = self.next_id();
        self.entries.push(value);
        id
    }

    pub fn get(&self, id: K) -> Option<&V> {
        self.entries.get(id.index())
    }

    pub fn get_mut(&mut self, id: K) -> Option<&mut V> {
        self.entries.get_mut(id.index())
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn iter(&self) -> impl ExactSizeIterator<Item = (K, &V)> {
        self.entries
            .iter()
            .enumerate()
            .map(|(i, v)| (K::from_index(i), v))
    }

    pub fn iter_mut(&mut self) -> impl ExactSizeIterator<Item = (K, &mut V)> {
        self.entries
            .iter_mut()
            .enumerate()
            .map(|(i, v)| (K::from_index(i), v))
    }

    pub fn values(&self) -> std::slice::Iter<'_, V> {
        self.entries.iter()
    }
}

impl<K: Id, V> Default for IdTable<K, V> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K, V: Clone> Clone for IdTable<K, V> {
    fn clone(&self) -> Self {
        Self { entries: self.entries.clone(), _key: PhantomData }
    }
}

impl<K: Id, V> Index<K> for IdTable<K, V> {
    type Output = V;

    fn index(&self, id: K) -> &Self::Output {
        &self.entries[id.index()]
    }
}

impl<K: Id, V> IndexMut<K> for IdTable<K, V> {
    fn index_mut(&mut self, id: K) -> &mut Self::Output {
        &mut self.entries[id.index()]
    }
}

impl<K, V: fmt::Debug> fmt::Debug for IdTable<K, V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.entries.fmt(f)
    }
}

/// A dense side-table mapping ids from an `IdTable` to stage-local data.
/// Indexing with an id from any other name space fails to compile.
#[derive(PartialEq, Eq)]
pub struct IdMap<K, V> {
    slots: Vec<Option<V>>,
    _key: PhantomData<fn(K) -> K>,
}

impl<K: Id, V> IdMap<K, V> {
    pub fn new() -> Self {
        Self { slots: Vec::new(), _key: PhantomData }
    }

    pub fn insert(&mut self, id: K, value: V) -> Option<V> {
        let idx = id.index();
        if idx >= self.slots.len() {
            self.slots.resize_with(idx + 1, || None);
        }
        self.slots[idx].replace(value)
    }

    pub fn get(&self, id: K) -> Option<&V> {
        self.slots.get(id.index()).and_then(Option::as_ref)
    }

    pub fn contains(&self, id: K) -> bool {
        self.get(id).is_some()
    }

    pub fn values(&self) -> impl Iterator<Item = &V> {
        self.slots.iter().filter_map(Option::as_ref)
    }
}

impl<K: Id, V> Default for IdMap<K, V> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K: Id, V> Index<K> for IdMap<K, V> {
    type Output = V;

    fn index(&self, id: K) -> &Self::Output {
        self.get(id).expect("id has no entry in this side-table")
    }
}

impl<K, V: fmt::Debug> fmt::Debug for IdMap<K, V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.slots.fmt(f)
    }
}

/// The machine-type lattice. Unlike the sema `CType`, this is meant to be an
/// *open* set (ME-1 design update, MIR-TY-1): additions like `f80`, `_BitInt`
/// widths, or aggregate blobs belong here and to their introducing lowering,
/// and no pass elsewhere should assume it is closed.
///
/// `Agg` is an opaque blob (hir_design.org §4): aggregates exist only as
/// storage, reached through their address — they never flow as values and are
/// never the width of a load or store.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[allow(dead_code)]
pub enum Type {
    Void,
    I8,
    I16,
    I32,
    I64,
    I128,
    F32,
    F64,
    // x87 binary64-extended (`long double`): 10 value bytes in a 16-byte,
    // 16-aligned object (psABI §3.1.2)
    F80,
    // IEEE binary128 (`_Float128`): 16 bytes, passed in one XMM register
    // (SSE class, psABI §3.2.3), arithmetic via libgcc helpers.
    F128,
    // IEEE binary16 (`_Float16`): 2 bytes in the low half of an XMM
    // register; arithmetic is evaluated in `float` (FLT_EVAL_METHOD 0)
    // with results narrowed on store/pass/return, as gcc does.
    F16,
    Ptr,
    Agg { size: usize, align: usize },
}

#[allow(dead_code)]
impl Type {
    pub fn size(&self) -> usize {
        match self {
            Type::Void => 0,
            Type::I8 => 1,
            Type::I16 | Type::F16 => 2,
            Type::I32 | Type::F32 => 4,
            Type::I64 | Type::F64 | Type::Ptr => 8,
            Type::I128 | Type::F80 | Type::F128 => 16,
            Type::Agg { size, .. } => *size,
        }
    }

    /// Alignment in bytes: a scalar aligns to its size; a blob carries its own.
    pub fn align(&self) -> usize {
        match self {
            Type::Agg { align, .. } => *align,
            other => other.size().max(1),
        }
    }

    pub fn is_agg(&self) -> bool {
        matches!(self, Type::Agg { .. })
    }

    pub fn is_float(&self) -> bool {
        matches!(
            self,
            Type::F32 | Type::F64 | Type::F80 | Type::F128 | Type::F16
        )
    }

    /// The rank of a float type's precision: `f16` < `f32` < `f64` < `f80` < `f128`.
    pub fn float_rank(&self) -> Option<u8> {
        match self {
            Type::F16 => Some(0),
            Type::F32 => Some(1),
            Type::F64 => Some(2),
            Type::F80 => Some(3),
            Type::F128 => Some(4),
            _ => None,
        }
    }
}

/// Where a bit-field member lives (N3220 6.7.3.2p11, psABI §3.1.2): the
/// `width` bits starting `shift` bits above the least significant bit of a
/// little-endian access unit of `size` bytes at the member's byte offset,
/// read sign- or zero-extended per `signed`. The unit is the smallest
/// naturally aligned power-of-two one holding all the bits, never wider
/// than the declared type, so a store rewrites no byte outside that type's
/// unit — except for a packed bit-field with no such unit inside its
/// record: its unit is exactly the bytes it spans, unaligned, of any size
/// up to nine (a 64-bit field from mid-byte).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BitField {
    pub size: u8,
    pub shift: u32,
    pub width: u32,
    pub signed: bool,
}

impl BitField {
    /// The accesses that make up the unit, low bytes first: one for a
    /// power-of-two size up to 8, else greedy power-of-two pieces (`<= 8`
    /// bytes each) as `(byte_offset, Type)`.
    pub fn pieces(self) -> impl Iterator<Item = (u64, Type)> {
        let mut at = 0u64;
        let total = u64::from(self.size);
        std::iter::from_fn(move || {
            let rem = total - at;
            if rem == 0 {
                return None;
            }
            let ty = if rem >= 8 {
                Type::I64
            } else if rem >= 4 {
                Type::I32
            } else if rem >= 2 {
                Type::I16
            } else {
                Type::I8
            };
            let off = at;
            at += ty.size() as u64;
            Some((off, ty))
        })
    }

    /// The field's value bits, right-aligned.
    pub fn mask(self) -> u64 {
        u64::MAX >> (64 - self.width)
    }

    pub fn mask_128(self) -> u128 {
        u128::MAX >> (128 - self.width)
    }

    /// A value reduced to the field's width and extended back to 64 bits:
    /// what a store keeps (modulo 2^width, as gcc converts).
    pub fn truncate(self, v: i64) -> i64 {
        let up = 64 - self.width;
        if self.signed {
            (v << up) >> up
        } else {
            ((v as u64) << up >> up) as i64
        }
    }

    pub fn truncate_128(self, v: i128) -> i128 {
        let up = 128 - self.width;
        if self.signed {
            (v << up) >> up
        } else {
            ((v as u128) << up >> up) as i128
        }
    }
}

/// An x87 binary64-extended value, the `f80` constant form: sign and 15-bit
/// biased exponent, and a 64-bit significand whose top (integer) bit is
/// explicit — exactly the ten bytes `fld`/`fstp tbyte` move, little-endian
/// significand first. Rust has no `f80`, so constants are built bit-exactly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct F80 {
    pub sign_exp: u16,
    pub mant: u64,
}

/// Narrow a binary32 value carried in an f64 without quieting a NaN.
pub fn f32_bits(value: f64) -> u32 {
    if value.is_nan() {
        let bits = value.to_bits();
        let sign = ((bits >> 32) as u32) & 0x8000_0000;
        let payload = ((bits >> 29) as u32) & 0x007f_ffff;
        sign | 0x7f80_0000 | payload.max(1)
    } else {
        (value as f32).to_bits()
    }
}

impl F80 {
    const BIAS: i64 = 16383;
    const INF_EXP: u16 = 0x7FFF;

    /// `(-1)^neg · (m + sticky) · 2^e2`, rounded once to nearest-even, where
    /// `sticky` stands for nonzero bits below `m`'s last one: subnormals and
    /// overflow to infinity included.
    pub fn round(neg: bool, m: u128, e2: i64, sticky: bool) -> Self {
        let sign = if neg { 0x8000 } else { 0 };
        let (r, q) = round_significand(m, e2, sticky, 64, 1 - Self::BIAS);
        if r == 0 {
            return Self { sign_exp: sign, mant: 0 };
        }
        if r >> 63 == 0 {
            // subnormal: biased exponent 0, integer bit clear
            return Self { sign_exp: sign, mant: r as u64 };
        }
        let exp = q + 63;
        if exp > Self::BIAS {
            return Self::inf(neg);
        }
        Self { sign_exp: sign | (exp + Self::BIAS) as u16, mant: r as u64 }
    }

    // the default quiet NaN constant folding produces, as gcc's does
    const NAN: Self = Self { sign_exp: Self::INF_EXP, mant: 0xC000_0000_0000_0000 };

    fn inf(neg: bool) -> Self {
        let sign = if neg { 0x8000 } else { 0 };
        Self { sign_exp: sign | Self::INF_EXP, mant: 1 << 63 }
    }

    fn is_neg(self) -> bool {
        self.sign_exp & 0x8000 != 0
    }

    fn is_nan(self) -> bool {
        self.sign_exp & 0x7FFF == Self::INF_EXP && self.mant << 1 != 0
    }

    // a NaN operand propagates, quieted
    fn quiet(self) -> Self {
        Self { sign_exp: self.sign_exp, mant: self.mant | 1 << 62 }
    }

    // `(sign, m, e)` with value `m · 2^e`, or `None` for an infinity or NaN
    fn finite(self) -> Option<(bool, u64, i64)> {
        let biased = i64::from(self.sign_exp & 0x7FFF);
        if biased == i64::from(Self::INF_EXP) {
            return None;
        }
        Some((self.is_neg(), self.mant, biased.max(1) - Self::BIAS - 63))
    }
}

// IEEE 754 arithmetic on `f80` constants, each result rounded once from the
// exact one (round to nearest-even); a NaN operand propagates quieted, an
// invalid operation gives the default NaN
impl std::ops::Neg for F80 {
    type Output = Self;

    fn neg(self) -> Self {
        Self { sign_exp: self.sign_exp ^ 0x8000, mant: self.mant }
    }
}

impl std::ops::Add for F80 {
    type Output = Self;

    fn add(self, other: Self) -> Self {
        if self.is_nan() || other.is_nan() {
            return if self.is_nan() { self } else { other }.quiet();
        }
        let (Some((sa, ma, ea)), Some((sb, mb, eb))) = (self.finite(), other.finite()) else {
            return match (self.finite(), other.finite()) {
                (None, None) if self.is_neg() != other.is_neg() => Self::NAN,
                (None, _) => self,
                _ => other,
            };
        };
        if mb == 0 {
            // x + 0 is x, and -0 + -0 is -0; +0 + -0 is +0
            return if ma == 0 && sa != sb {
                Self::round(false, 0, 0, false)
            } else {
                self
            };
        }
        if ma == 0 {
            return other;
        }
        // `a` has the larger exponent; b's bits beyond 63 places below a's
        // significand only matter as a sticky bit
        let ((sa, ma, ea), (sb, mb, eb)) = if ea >= eb {
            ((sa, ma, ea), (sb, mb, eb))
        } else {
            ((sb, mb, eb), (sa, ma, ea))
        };
        let d = ea - eb;
        let (a, b, e, sticky) = if d <= 63 {
            (u128::from(ma) << d, u128::from(mb), eb, false)
        } else {
            let s = d - 63;
            let b = if s >= 64 { 0 } else { mb >> s };
            let lost = s >= 64 || mb & ((1u64 << s) - 1) != 0;
            (u128::from(ma) << 63, u128::from(b), ea - 63, lost)
        };
        if sa == sb {
            return Self::round(sa, a + b, e, sticky);
        }
        // a - (b + f) with 0 < f < 1 is (a - b - 1) + (1 - f): still sticky
        match a.cmp(&b) {
            std::cmp::Ordering::Greater => Self::round(sa, a - b - u128::from(sticky), e, sticky),
            std::cmp::Ordering::Less => Self::round(sb, b - a, e, false),
            std::cmp::Ordering::Equal => Self::round(false, 0, 0, false),
        }
    }
}

impl std::ops::Sub for F80 {
    type Output = Self;

    fn sub(self, other: Self) -> Self {
        self + -other
    }
}

impl std::ops::Mul for F80 {
    type Output = Self;

    fn mul(self, other: Self) -> Self {
        if self.is_nan() || other.is_nan() {
            return if self.is_nan() { self } else { other }.quiet();
        }
        let neg = self.is_neg() != other.is_neg();
        match (self.finite(), other.finite()) {
            (Some((_, ma, ea)), Some((_, mb, eb))) => {
                Self::round(neg, u128::from(ma) * u128::from(mb), ea + eb, false)
            }
            // infinity times zero is invalid
            _ if self.is_zero() || other.is_zero() => Self::NAN,
            _ => Self::inf(neg),
        }
    }
}

impl std::ops::Div for F80 {
    type Output = Self;

    fn div(self, other: Self) -> Self {
        if self.is_nan() || other.is_nan() {
            return if self.is_nan() { self } else { other }.quiet();
        }
        let neg = self.is_neg() != other.is_neg();
        let (Some((_, ma, ea)), Some((_, mb, eb))) = (self.finite(), other.finite()) else {
            return match (self.finite(), other.finite()) {
                (None, None) => Self::NAN,
                (None, _) => Self::inf(neg),
                _ => Self::round(neg, 0, 0, false),
            };
        };
        match (ma == 0, mb == 0) {
            (true, true) => return Self::NAN,
            (false, true) => return Self::inf(neg),
            (true, false) => return Self::round(neg, 0, 0, false),
            (false, false) => {}
        }
        // normalized significands make the quotient 64..65 bits; two more
        // and the remainder as sticky bit suffice for one rounding
        let (za, zb) = (ma.leading_zeros(), mb.leading_zeros());
        let (ma, mb) = (u128::from(ma << za), u128::from(mb << zb));
        let (q1, r1) = ((ma << 64) / mb, (ma << 64) % mb);
        let q = (q1 << 2) | ((r1 << 2) / mb);
        let sticky = (r1 << 2) % mb != 0;
        let e = (ea - i64::from(za)) - (eb - i64::from(zb)) - 66;
        Self::round(neg, q, e, sticky)
    }
}

impl F80 {
    /// The order of two values, `None` if either is a NaN (`-0 == +0`).
    pub fn compare(self, other: Self) -> Option<std::cmp::Ordering> {
        if self.is_nan() || other.is_nan() {
            return None;
        }
        let key = |x: Self| {
            let mag = i128::from(x.sign_exp & 0x7FFF) << 64 | i128::from(x.mant);
            if x.is_neg() { -mag } else { mag }
        };
        Some(key(self).cmp(&key(other)))
    }

    /// The value rounded once to binary32 (`single`) or binary64, as an
    /// `f64` (exact in `f32` when `single`).
    pub fn to_float(self, single: bool) -> f64 {
        let (p, emin, emax) = if single {
            (24, -126, 127)
        } else {
            (53, -1022, 1023)
        };
        let Some((neg, m, e)) = self.finite() else {
            if self.is_nan() {
                // the sign and the payload's top bits survive, quieted
                let frac = (self.mant << 1 >> 12) | 1 << 51;
                return f64::from_bits(u64::from(self.is_neg()) << 63 | 0x7FF << 52 | frac);
            }
            return if self.is_neg() {
                f64::NEG_INFINITY
            } else {
                f64::INFINITY
            };
        };
        let (r, q) = round_significand(u128::from(m), e, false, p, emin);
        let mag = if r == 0 {
            0.0
        } else if q + i64::from(128 - r.leading_zeros()) - 1 > emax {
            f64::INFINITY
        } else {
            // r < 2^53 and q >= -1074: both factors and the product are exact
            let pow2 = if q >= -1022 {
                f64::from_bits(((q + 1023) as u64) << 52)
            } else {
                f64::from_bits(1u64 << (q + 1074))
            };
            r as f64 * pow2
        };
        if neg { -mag } else { mag }
    }

    /// The exact `f80` of a binary64 (every `f64` is one).
    pub fn from_f64(x: f64) -> Self {
        let bits = x.to_bits();
        let neg = bits >> 63 == 1;
        let exp = ((bits >> 52) & 0x7FF) as i64;
        let frac = bits & ((1 << 52) - 1);
        if exp == 0x7FF {
            let sign = if neg { 0x8000 } else { 0 };
            return Self { sign_exp: sign | Self::INF_EXP, mant: 1 << 63 | frac << 11 };
        }
        let (m, e2) = if exp == 0 {
            (frac, -1074)
        } else {
            (frac | 1 << 52, exp - 1075)
        };
        Self::round(neg, u128::from(m), e2, false)
    }

    /// The exact `f80` of an integer `(-1)^neg · mag` (64 bits always fit).
    pub fn from_int(neg: bool, mag: u64) -> Self {
        Self::round(neg, u128::from(mag), 0, false)
    }

    /// The `f80` rounded once from a 128-bit integer `(-1)^neg · mag`.
    pub fn from_int128(neg: bool, mag: u128) -> Self {
        Self::round(neg, mag, 0, false)
    }

    pub fn is_zero(self) -> bool {
        self.sign_exp & 0x7FFF == 0 && self.mant == 0
    }

    /// The value truncated toward zero as `(neg, mag)` if finite and strictly
    /// below 2^128 in magnitude (exact for every integer up to 128 bits).
    pub fn trunc_int128(self) -> Option<(bool, u128)> {
        let biased = i64::from(self.sign_exp & 0x7FFF);
        if biased == i64::from(Self::INF_EXP) {
            return None;
        }
        // value = mant · 2^(e - 63), with `e` the unbiased exponent
        let e = biased.max(1) - Self::BIAS;
        if e >= 128 {
            return None;
        }
        let shift = 63 - e;
        let mag = if shift >= 64 {
            0
        } else if shift >= 0 {
            u128::from(self.mant >> shift)
        } else {
            u128::from(self.mant) << -shift
        };
        let neg = self.sign_exp & 0x8000 != 0 && mag != 0;
        Some((neg, mag))
    }

    /// The value truncated toward zero, if it is finite and below 2^100 in
    /// magnitude (enough for every integer range check).
    pub fn trunc_i128(self) -> Option<i128> {
        let (neg, mag) = self.trunc_int128()?;
        if neg {
            if mag > (1u128 << 127) {
                return None;
            }
            Some((mag.wrapping_neg()) as i128)
        } else {
            i128::try_from(mag).ok()
        }
    }
}

/// An IEEE binary16 value as its 16 stored bits (`_Float16`):
/// 1 sign, 5 exponent, 10 fraction bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct F16(pub u16);

impl F16 {
    const BIAS: i64 = 15;

    /// `(-1)^neg · (m + sticky) · 2^e2` rounded once to nearest-even.
    pub fn round(neg: bool, m: u128, e2: i64, sticky: bool) -> Self {
        let sign = if neg { 0x8000u16 } else { 0 };
        let (r, q) = round_significand(m, e2, sticky, 11, 1 - Self::BIAS);
        if r == 0 {
            return Self(sign);
        }
        if r >> 10 == 0 {
            return Self(sign | r as u16);
        }
        let exp = q + 10;
        if exp > Self::BIAS {
            return Self(sign | 0x7C00);
        }
        Self(sign | (((exp + Self::BIAS) as u16) << 10) | (r as u16 - 0x400))
    }

    pub fn is_neg(self) -> bool {
        self.0 >> 15 == 1
    }
    pub fn is_nan(self) -> bool {
        (self.0 >> 10) & 0x1F == 0x1F && self.0 & 0x3FF != 0
    }
    pub fn is_zero(self) -> bool {
        self.0 & 0x7FFF == 0
    }

    fn finite(self) -> Option<(bool, u128, i64)> {
        let biased = ((self.0 >> 10) & 0x1F) as i64;
        if biased == 0x1F {
            return None;
        }
        let frac = u128::from(self.0 & 0x3FF);
        let mant = if biased == 0 {
            frac
        } else {
            (1u128 << 10) | frac
        };
        Some((self.is_neg(), mant, biased.max(1) - Self::BIAS - 10))
    }

    /// The exact binary16 of a binary64, rounded once.
    pub fn from_f64(x: f64) -> Self {
        let bits = x.to_bits();
        let neg = bits >> 63 == 1;
        let exp = ((bits >> 52) & 0x7FF) as i64;
        let frac = bits & ((1 << 52) - 1);
        if exp == 0x7FF {
            let sign = if neg { 0x8000u16 } else { 0 };
            return if frac != 0 {
                Self(sign | 0x7C00 | ((frac >> 42) as u16) | 0x200)
            } else {
                Self(sign | 0x7C00)
            };
        }
        if exp == 0 {
            Self::round(neg, u128::from(frac), -1074, false)
        } else {
            Self::round(neg, u128::from(frac | (1 << 52)), exp - 1023 - 52, false)
        }
    }

    /// The exact binary16 of a binary32, rounded once.
    pub fn from_f32(x: f32) -> Self {
        Self::from_f64(f64::from(x))
    }

    /// The binary16 of an x87 extended, rounded once from its parts.
    pub fn from_f80(x: F80) -> Self {
        match x.finite() {
            Some((neg, mant, e2)) => Self::round(neg, u128::from(mant), e2, false),
            None => {
                let sign = if x.is_neg() { 0x8000u16 } else { 0 };
                if x.is_nan() {
                    Self(sign | 0x7C00 | ((x.mant >> 53) as u16) | 0x200)
                } else {
                    Self(sign | 0x7C00)
                }
            }
        }
    }

    /// The exact binary64 of a binary16.
    pub fn to_f64(self) -> f64 {
        let Some((neg, m, e)) = self.finite() else {
            if self.is_nan() {
                let frac = (u64::from(self.0 & 0x3FF) << 42) | (1 << 51);
                return f64::from_bits((u64::from(self.is_neg()) << 63) | 0x7FF << 52 | frac);
            }
            return if self.is_neg() {
                f64::NEG_INFINITY
            } else {
                f64::INFINITY
            };
        };
        let mag = m as f64 * libm_pow2(e);
        if neg { -mag } else { mag }
    }

    pub fn to_f32(self) -> f32 {
        self.to_f64() as f32
    }

    /// The exact binary16 of an integer `(-1)^neg · mag`.
    pub fn from_int(neg: bool, mag: u64) -> Self {
        Self::round(neg, u128::from(mag), 0, false)
    }

    /// The binary16 rounded once from a 128-bit integer `(-1)^neg · mag`.
    pub fn from_int128(neg: bool, mag: u128) -> Self {
        Self::round(neg, mag, 0, false)
    }

    /// The value truncated toward zero, if finite and fitting `i128`.
    pub fn trunc_i128(self) -> Option<i128> {
        let (neg, m, e) = self.finite()?;
        let mag: u128 = if e >= 0 {
            if e >= 128 {
                return None;
            }
            m.checked_shl(e as u32)?
        } else if e <= -128 {
            0
        } else {
            m >> (-e) as u32
        };
        if mag > i128::MAX as u128 + 1 {
            return None;
        }
        let v = mag as i128;
        Some(if neg { v.wrapping_neg() } else { v })
    }
}

fn libm_pow2(e: i64) -> f64 {
    // exact for the f16 exponent range
    f64::from_bits(((e + 1023) as u64) << 52)
}

/// An IEEE binary128 value as its 128 stored bits (sign, 15-bit biased
/// exponent, 112 fraction bits), the `_Float128` constant form: no `f128`
/// in Rust, so constants and constant-folded arithmetic are built
/// bit-exactly here; everything else goes through libgcc at runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct F128(pub u128);

// A 256-bit unsigned intermediate for exact binary128 arithmetic.
#[derive(Clone, Copy, Default)]
struct U256 {
    hi: u128,
    lo: u128,
}

impl U256 {
    fn from_u128(v: u128) -> Self {
        Self { hi: 0, lo: v }
    }
    fn is_zero(self) -> bool {
        self.hi == 0 && self.lo == 0
    }
    fn bits(self) -> u32 {
        if self.hi != 0 {
            256 - self.hi.leading_zeros()
        } else {
            128 - self.lo.leading_zeros()
        }
    }
    fn bit(self, i: u32) -> bool {
        if i < 128 {
            (self.lo >> i) & 1 == 1
        } else {
            (self.hi >> (i - 128)) & 1 == 1
        }
    }
    fn shl(self, n: u32) -> Self {
        if n >= 256 {
            return Self::default();
        }
        if n == 0 {
            return self;
        }
        if n < 128 {
            Self { hi: (self.hi << n) | (self.lo >> (128 - n)), lo: self.lo << n }
        } else {
            Self { hi: self.lo << (n - 128), lo: 0 }
        }
    }
    fn shr(self, n: u32) -> Self {
        if n >= 256 {
            return Self::default();
        }
        if n == 0 {
            return self;
        }
        if n < 128 {
            Self { hi: self.hi >> n, lo: (self.lo >> n) | (self.hi << (128 - n)) }
        } else {
            Self { hi: 0, lo: self.hi >> (n - 128) }
        }
    }
    // `self >> n`, with whether any shifted-out bit was set.
    fn shr_sticky(self, n: u32) -> (Self, bool) {
        if n == 0 {
            return (self, false);
        }
        if n >= 256 {
            return (Self::default(), !self.is_zero());
        }
        let lost = !self.shl(256 - n).is_zero();
        (self.shr(n), lost)
    }
    fn add(self, o: Self) -> Self {
        let (lo, c) = self.lo.overflowing_add(o.lo);
        Self { hi: self.hi.wrapping_add(o.hi).wrapping_add(u128::from(c)), lo }
    }
    fn sub(self, o: Self) -> Self {
        let (lo, b) = self.lo.overflowing_sub(o.lo);
        Self { hi: self.hi.wrapping_sub(o.hi).wrapping_sub(u128::from(b)), lo }
    }
    fn mul_u128(a: u128, b: u128) -> Self {
        let (a1, a0) = ((a >> 64) as u128, a & 0xFFFF_FFFF_FFFF_FFFF);
        let (b1, b0) = ((b >> 64) as u128, b & 0xFFFF_FFFF_FFFF_FFFF);
        let (p00, p01, p10, p11) = (a0 * b0, a0 * b1, a1 * b0, a1 * b1);
        let (lo, c1) = p00.overflowing_add(p01 << 64);
        let (lo, c2) = lo.overflowing_add(p10 << 64);
        let hi = p11
            .wrapping_add(p01 >> 64)
            .wrapping_add(p10 >> 64)
            .wrapping_add(u128::from(c1))
            .wrapping_add(u128::from(c2));
        Self { hi, lo }
    }
    fn cmp256(self, o: Self) -> std::cmp::Ordering {
        self.hi.cmp(&o.hi).then(self.lo.cmp(&o.lo))
    }
    // Divide by a (< 2^127) divisor: binary long division over all bits.
    fn divmod_u128(self, d: u128) -> (Self, u128) {
        debug_assert!(d < (1u128 << 127));
        let mut q = Self::default();
        let mut rem: u128 = 0;
        for i in (0..256u32).rev() {
            rem = (rem << 1) | u128::from(self.bit(i));
            if rem >= d {
                rem -= d;
                if i < 128 {
                    q.lo |= 1u128 << i;
                } else {
                    q.hi |= 1u128 << (i - 128);
                }
            }
        }
        (q, rem)
    }
}

impl F128 {
    const BIAS: i64 = 16383;
    const INF_EXP: u128 = 0x7FFF;

    /// `(-1)^neg · (m + sticky) · 2^e2` rounded once to nearest-even to
    /// binary128 (subnormals and overflow to infinity included).
    pub fn round(neg: bool, m: u128, e2: i64, sticky: bool) -> Self {
        let sign = if neg { 1u128 << 127 } else { 0 };
        let (r, q) = round_significand(m, e2, sticky, 113, 1 - Self::BIAS);
        if r == 0 {
            return Self(sign);
        }
        if r >> 112 == 0 {
            return Self(sign | r); // subnormal: biased exponent 0, fraction r
        }
        let exp = q + 112;
        if exp > Self::BIAS {
            return Self::inf(neg);
        }
        Self(sign | (((exp + Self::BIAS) as u128) << 112) | (r & ((1u128 << 112) - 1)))
    }

    fn round256(neg: bool, m: U256, e2: i64, sticky: bool) -> Self {
        let bits = m.bits();
        if bits <= 128 {
            return Self::round(neg, m.lo, e2, sticky);
        }
        let extra = bits - 128;
        let (kept, lost) = m.shr_sticky(extra);
        Self::round(neg, kept.lo, e2 + i64::from(extra), sticky || lost)
    }

    // the default quiet NaN constant folding produces, as gcc's does
    const NAN: Self = Self((0x7FFFu128 << 112) | (1u128 << 111));

    fn inf(neg: bool) -> Self {
        Self(((neg as u128) << 127) | (Self::INF_EXP << 112))
    }

    pub fn is_neg(self) -> bool {
        self.0 >> 127 == 1
    }

    pub fn is_nan(self) -> bool {
        (self.0 >> 112) & 0x7FFF == Self::INF_EXP && self.0 & ((1u128 << 112) - 1) != 0
    }

    fn quiet(self) -> Self {
        Self(self.0 | (1u128 << 111))
    }

    pub fn is_zero(self) -> bool {
        self.0 & ((1u128 << 127) - 1) == 0
    }

    // `(sign, m113, e2)` with value `m · 2^e2`, or `None` for inf/NaN;
    // `m` carries the implicit bit for normals.
    fn finite(self) -> Option<(bool, u128, i64)> {
        let biased = ((self.0 >> 112) & 0x7FFF) as i64;
        if biased == 0x7FFF {
            return None;
        }
        let frac = self.0 & ((1u128 << 112) - 1);
        let mant = if biased == 0 {
            frac
        } else {
            (1u128 << 112) | frac
        };
        Some((self.is_neg(), mant, biased.max(1) - Self::BIAS - 112))
    }

    /// The exact binary128 of a binary64 (every `f64` is one).
    pub fn from_f64(x: f64) -> Self {
        let bits = x.to_bits();
        let neg = bits >> 63 == 1;
        let exp = ((bits >> 52) & 0x7FF) as i64;
        let frac = bits & ((1 << 52) - 1);
        if exp == 0x7FF {
            let sign = (neg as u128) << 127;
            return if frac != 0 {
                Self(sign | (Self::INF_EXP << 112) | ((frac as u128) << 60))
            } else {
                Self::inf(neg)
            };
        }
        let ufrac = frac as u128;
        if exp == 0 {
            Self::round(neg, ufrac, -1074, false)
        } else {
            Self::round(neg, (ufrac | (1 << 52)) << 60, exp - 1023 - 52 - 60, false)
        }
    }

    /// The exact binary128 of an integer `(-1)^neg · mag` (64 bits always fit).
    pub fn from_int(neg: bool, mag: u64) -> Self {
        Self::round(neg, u128::from(mag), 0, false)
    }

    /// The binary128 rounded once from a 128-bit integer `(-1)^neg · mag`.
    pub fn from_int128(neg: bool, mag: u128) -> Self {
        Self::round(neg, mag, 0, false)
    }

    /// The value rounded once to binary64
    pub fn to_f64(self) -> f64 {
        f64::from_bits(self.to_float_bits(53, -1022, 1023))
    }

    /// The value rounded once to binary32, as an `f32`.
    pub fn to_f32(self) -> f32 {
        f32::from_bits(self.to_float_bits(24, -126, 127) as u32)
    }

    fn to_float_bits(self, p: i64, emin: i64, emax: i64) -> u64 {
        let (sign_shift, bias, exp_shift, frac_bits) = if p == 53 {
            (63, 1023i64, 52, 52)
        } else {
            (31, 127i64, 23, 23)
        };
        let sign = u64::from(self.is_neg()) << sign_shift;
        let inf = sign | (((2 * bias + 1) as u64) << exp_shift);
        let (neg, m, e) = match self.finite() {
            Some(v) => v,
            None => {
                if self.is_nan() {
                    let frac = ((self.0 & ((1u128 << 112) - 1)) >> (112 - frac_bits)) as u64
                        | 1 << (frac_bits - 1);
                    return inf | frac;
                }
                return inf;
            }
        };
        let _ = neg;
        let (r, q) = round_significand(m, e, false, p, emin);
        if r == 0 {
            return sign;
        }
        let exp = q + p - 1;
        if exp > emax {
            return inf;
        }
        if exp < emin {
            // subnormal in the target format: r is already at its quantum
            return sign | r as u64;
        }
        let frac = (r & ((1u128 << (p - 1)) - 1)) as u64;
        sign | (((exp + bias) as u64) << exp_shift) | frac
    }

    /// The order of two values, `None` if either is a NaN (`-0 == +0`).
    pub fn compare(self, other: Self) -> Option<std::cmp::Ordering> {
        if self.is_nan() || other.is_nan() {
            return None;
        }
        let mag = |x: Self| x.0 & ((1u128 << 127) - 1);
        Some(match (self.is_neg(), other.is_neg()) {
            (true, true) => mag(other).cmp(&mag(self)),
            (false, false) => mag(self).cmp(&mag(other)),
            (true, false) => {
                if mag(self) == 0 && mag(other) == 0 {
                    std::cmp::Ordering::Equal
                } else {
                    std::cmp::Ordering::Less
                }
            }
            (false, true) => {
                if mag(self) == 0 && mag(other) == 0 {
                    std::cmp::Ordering::Equal
                } else {
                    std::cmp::Ordering::Greater
                }
            }
        })
    }

    /// The exact binary128 of an x87 extended value.
    pub fn from_f80(x: F80) -> Self {
        match x.finite() {
            Some((neg, mant, e2)) => {
                // mant is 64 bits incl. the integer bit; place it at the
                // top of a 256-bit window and round once (exact).
                Self::round256(
                    neg,
                    U256::from_u128(u128::from(mant)).shl(64),
                    e2 - 64,
                    false,
                )
            }
            None => {
                let sign = (x.sign_exp & 0x8000) as u128;
                if x.is_nan() {
                    Self((sign << 112) | (Self::INF_EXP << 112) | ((u128::from(x.mant) >> 1) << 49))
                } else {
                    Self::inf(x.is_neg())
                }
            }
        }
    }

    /// The binary128 rounded once to x87 extended.
    pub fn to_f80(self) -> F80 {
        let Some((neg, m, e)) = self.finite() else {
            let sign = if self.is_neg() { 0x8000 } else { 0 };
            return if self.is_nan() {
                let frac = ((self.0 & ((1u128 << 112) - 1)) >> 49) as u64 | 0xC000_0000_0000_0000;
                F80 { sign_exp: sign | F80::INF_EXP, mant: frac }
            } else {
                F80::inf(self.is_neg())
            };
        };
        let (r, q) = round_significand(m, e, false, 64, 1 - F80::BIAS);
        if r == 0 {
            return F80 { sign_exp: if neg { 0x8000 } else { 0 }, mant: 0 };
        }
        if r >> 63 == 0 {
            return F80 { sign_exp: if neg { 0x8000 } else { 0 }, mant: r as u64 };
        }
        let exp = q + 63;
        if exp > F80::BIAS {
            return F80::inf(neg);
        }
        F80 {
            sign_exp: (if neg { 0x8000 } else { 0 }) | (exp + F80::BIAS) as u16,
            mant: r as u64,
        }
    }

    /// The value truncated toward zero as `(neg, mag)` if finite and strictly
    /// below 2^128 in magnitude (exact for every integer up to 128 bits).
    pub fn trunc_int128(self) -> Option<(bool, u128)> {
        let (neg, m, e) = self.finite()?;
        let mag: u128 = if e >= 0 {
            if e >= 128 {
                return None;
            }
            m.checked_shl(e as u32)?
        } else if e <= -128 {
            0
        } else {
            m >> (-e) as u32
        };
        Some((neg && mag != 0, mag))
    }

    /// The value truncated toward zero, if it is finite and fits `i128`
    /// (enough for every integer range check).
    pub fn trunc_i128(self) -> Option<i128> {
        let (neg, mag) = self.trunc_int128()?;
        if neg {
            if mag > (1u128 << 127) {
                return None;
            }
            Some((mag.wrapping_neg()) as i128)
        } else {
            i128::try_from(mag).ok()
        }
    }
}

impl std::ops::Neg for F128 {
    type Output = Self;
    fn neg(self) -> Self {
        Self(self.0 ^ (1u128 << 127))
    }
}

impl std::ops::Add for F128 {
    type Output = Self;
    fn add(self, other: Self) -> Self {
        if self.is_nan() || other.is_nan() {
            return if self.is_nan() { self } else { other }.quiet();
        }
        let (Some((sa, ma, ea)), Some((sb, mb, eb))) = (self.finite(), other.finite()) else {
            return match (self.finite(), other.finite()) {
                (None, None) if self.is_neg() != other.is_neg() => Self::NAN,
                (None, _) => self,
                _ => other,
            };
        };
        if mb == 0 {
            return if ma == 0 && sa != sb {
                Self::round(false, 0, 0, false)
            } else {
                self
            };
        }
        if ma == 0 {
            return other;
        }
        // `a` has the larger LSB exponent; align both into a 256-bit
        // window anchored 128 bits below a's significand.
        let ((sa, ma, ea), (sb, mb, eb)) = if ea >= eb {
            ((sa, ma, ea), (sb, mb, eb))
        } else {
            ((sb, mb, eb), (sa, ma, ea))
        };
        let d = ea - eb;
        let big = U256 { hi: ma, lo: 0 };
        let (small, sticky) = if d > 128 {
            let s = (d - 128) as u32;
            let (sh, lost) = U256::from_u128(mb).shr_sticky(s);
            (sh, lost)
        } else {
            (U256::from_u128(mb).shl(128 - d as u32), false)
        };
        let e = ea - 128;
        if sa == sb {
            Self::round256(sa, big.add(small), e, sticky)
        } else {
            match big.cmp256(small) {
                std::cmp::Ordering::Greater => Self::round256(
                    sa,
                    big.sub(small).sub(U256::from_u128(u128::from(sticky))),
                    e,
                    sticky,
                ),
                std::cmp::Ordering::Less => Self::round256(sb, small.sub(big), e, false),
                std::cmp::Ordering::Equal => Self::round(false, 0, 0, false),
            }
        }
    }
}

impl std::ops::Sub for F128 {
    type Output = Self;
    fn sub(self, other: Self) -> Self {
        self + -other
    }
}

impl std::ops::Mul for F128 {
    type Output = Self;
    fn mul(self, other: Self) -> Self {
        if self.is_nan() || other.is_nan() {
            return if self.is_nan() { self } else { other }.quiet();
        }
        let neg = self.is_neg() != other.is_neg();
        match (self.finite(), other.finite()) {
            (Some((_, ma, ea)), Some((_, mb, eb))) => {
                Self::round256(neg, U256::mul_u128(ma, mb), ea + eb, false)
            }
            _ if self.is_zero() || other.is_zero() => Self::NAN,
            _ => Self::inf(neg),
        }
    }
}

impl std::ops::Div for F128 {
    type Output = Self;
    fn div(self, other: Self) -> Self {
        if self.is_nan() || other.is_nan() {
            return if self.is_nan() { self } else { other }.quiet();
        }
        let neg = self.is_neg() != other.is_neg();
        let (Some((_, ma, ea)), Some((_, mb, eb))) = (self.finite(), other.finite()) else {
            return match (self.finite(), other.finite()) {
                (None, None) => Self::NAN,
                (None, _) => Self::inf(neg),
                _ => Self::round(neg, 0, 0, false),
            };
        };
        match (ma == 0, mb == 0) {
            (true, true) => return Self::NAN,
            (false, true) => return Self::inf(neg),
            (true, false) => return Self::round(neg, 0, 0, false),
            (false, false) => {}
        }
        let dividend = U256 { hi: ma, lo: 0 };
        let (q, rem) = dividend.divmod_u128(mb);
        Self::round256(neg, q, ea - eb - 128, rem != 0)
    }
}

// `(m + sticky) · 2^e2` rounded to nearest-even to `p` significant bits, or
// to the subnormal quantum 2^(emin-p+1) below the normal range: `(r, q)`
// with the result `r · 2^q`, `r < 2^p` (0 when it rounds away). The caller
// checks the top against its maximum exponent.
fn round_significand(m: u128, e2: i64, sticky: bool, p: i64, emin: i64) -> (u128, i64) {
    if m == 0 {
        return (0, 0);
    }
    let top = e2 + i64::from(128 - m.leading_zeros()) - 1;
    let mut q = (top - p + 1).max(emin - p + 1);
    let shift = q - e2;
    let mut r = if shift <= 0 {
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
    if r >> p != 0 {
        r >>= 1; // rounded up to 2^p: still exact
        q += 1;
    }
    (r, q)
}

// LLVM's spelling of an x86 `fp80` constant: sign/exponent then significand
impl fmt::Display for F80 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "0xK{:04X}{:016X}", self.sign_exp, self.mant)
    }
}

/// Integer binary operators (ME-5). The full set is defined; the unsigned
/// variants are produced once unsigned types land.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub enum IBinOp {
    Add,
    Sub,
    Mul,
    SDiv,
    UDiv,
    SRem,
    URem,
    And,
    Or,
    Xor,
    Shl,
    AShr,
    LShr,
}

/// Maximum stack object alignment in bytes on x86-64, matching GCC.
pub const MAX_STACK_ALIGN: u32 = 1 << 28;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverflowOp {
    Add,
    Sub,
    Mul,
}

impl OverflowOp {
    pub fn bin_op(self) -> IBinOp {
        match self {
            Self::Add => IBinOp::Add,
            Self::Sub => IBinOp::Sub,
            Self::Mul => IBinOp::Mul,
        }
    }
}

/// Integer comparison predicates (ME-5). The signed and equality predicates are
/// produced by lowering in v1; the unsigned orderings arrive with unsigned
/// types. Result of an `icmp` is a 0/1 `int`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub enum IPred {
    Eq,
    Ne,
    SLt,
    SLe,
    SGt,
    SGe,
    ULt,
    ULe,
    UGt,
    UGe,
}

/// Floating binary operators (ME-6), at `f32` or `f64`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FBinOp {
    Add,
    Sub,
    Mul,
    Div,
}

/// Floating comparison predicates (ME-6), NaN behaviour explicit in the name:
/// the ordered `O*` predicates are false when either operand is NaN, `UNe`
/// (C's `!=`) is true, `ONe` is the ordered `!=` and `Uno` is true exactly
/// when either operand is NaN (the `<math.h>` quiet comparisons, 7.12.14).
/// `Q*` predicates have the same truth tables as their ordered relational
/// counterparts, but leave FE_INVALID clear on a quiet NaN (7.12.14).
/// Result of an `fcmp` is a 0/1 `int`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FPred {
    OEq,
    UNe,
    OLt,
    OLe,
    OGt,
    OGe,
    QLt,
    QLe,
    QGt,
    QGe,
    ONe,
    Uno,
}

/// Strictness of a floating-point instruction (MIR-TY-6): every FP op carries
/// one from day one so Annex F (`FENV_ACCESS`, `FP_CONTRACT`) and
/// `-ffast-math`-style relaxations arrive as new variants, not new fields.
/// v1 has only `Strict`: IEEE 754 semantics in the default environment.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum FpMode {
    #[default]
    Strict,
}

/// Compiler-generated floating-point environment operations. They flow as
/// calls so the restore can use libatomic's exception-raising routine.
#[derive(Clone, Copy)]
pub enum AtomicFenv {
    Hold,
    Clear,
    Update,
}

impl AtomicFenv {
    pub const ALL: [Self; 3] = [Self::Hold, Self::Clear, Self::Update];

    pub fn name(self) -> &'static str {
        match self {
            Self::Hold => "__chellsey_atomic_fenv_hold",
            Self::Clear => "__chellsey_atomic_fenv_clear",
            Self::Update => "__chellsey_atomic_fenv_update",
        }
    }
}

/// How an instruction interacts with the world beyond its result — the one
/// classification passes consult, shared by HIR and the BB IR
/// (hir_design.org §8). `Pure` operations may be deleted when unused, moved
/// or duplicated. `MayTrap` ones compute a pure result but can fault
/// (integer division, remainder and signaling FP comparisons), so they
/// stay in place unless proven safe. `Read`/`Write` touch memory. `Opaque` ones (calls,
/// `va_arg`, traps) may do anything and never move.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub enum Effect {
    Pure,
    MayTrap,
    Read,
    Write,
    Opaque,
}

/// Memory ordering for atomic operations and fences (C17 7.17.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[allow(dead_code)]
pub enum AtomicOrder {
    Relaxed,
    Consume,
    Acquire,
    Release,
    AcqRel,
    SeqCst,
}

impl fmt::Display for AtomicOrder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Relaxed => "relaxed",
            Self::Consume => "consume",
            Self::Acquire => "acquire",
            Self::Release => "release",
            Self::AcqRel => "acq_rel",
            Self::SeqCst => "seq_cst",
        })
    }
}

/// Read-modify-write operations supported on 1/2/4/8-byte atomic scalars.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[allow(dead_code)]
pub enum AtomicRmwOp {
    Add,
    Sub,
    And,
    Or,
    Xor,
}

impl fmt::Display for AtomicRmwOp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Add => "add",
            Self::Sub => "sub",
            Self::And => "and",
            Self::Or => "or",
            Self::Xor => "xor",
        })
    }
}

/// Undefined-behaviour assumptions carried by an integer op (ME-5 design
/// update, HIR-UB-1). Reserved from day one so `-fwrapv` etc. can suppress a
/// flag *at generation time*; unused (all `false`) in v1.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[allow(dead_code)]
pub struct UbFlags {
    pub no_signed_wrap: bool,
    pub no_unsigned_wrap: bool,
    pub exact: bool,
}

/// Value-conversion kinds for `convert` (ME-4). Under the canonical-64-bit
/// invariant (§2.3: every integer value lives sign- or zero-extended to the
/// full register per its C type), an integer conversion is either free
/// (widening — the canonical form already *is* the converted value) or a
/// re-extension of the low `N` bits per the *target*'s signedness — these.
/// Signedness lives here, in the operation; the machine types stay signless.
/// The float kinds (ME-6) carry the machine type of their float side; their
/// integer side is always the canonical 64-bit form, read as signed (`SIToF`)
/// or unsigned (`UIToF`), or produced truncated toward zero (`FToSI`/`FToUI`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CastKind {
    Sext8,
    Sext16,
    Sext32,
    Zext8,
    Zext16,
    Zext32,
    Sext64To128,
    Zext64To128,
    Trunc128To64,
    SIToF(Type),
    UIToF(Type),
    FToSI(Type),
    FToUI(Type),
    // to a wider float (exact) and to a narrower one (rounded): `from`, `to`
    FExt(Type, Type),
    FTrunc(Type, Type),
}

impl CastKind {
    /// Reduce a 64-bit two's-complement value to this cast's width and
    /// signedness — the exact semantics shared by runtime lowering and
    /// constant evaluation (N3220 6.3.1.3).
    pub fn apply(self, v: i64) -> i64 {
        match self {
            CastKind::Sext8 => v as i8 as i64,
            CastKind::Sext16 => v as i16 as i64,
            CastKind::Sext32 => v as i32 as i64,
            CastKind::Zext8 => v as u8 as i64,
            CastKind::Zext16 => v as u16 as i64,
            CastKind::Zext32 => v as u32 as i64,
            _ => unreachable!("float cast `{self}` has no integer constant form"),
        }
    }

    /// The float machine types on each side, `(operand, result)`; `None` is
    /// the integer side. Verifiers and the backend dispatch on this.
    pub fn float_sides(self) -> (Option<Type>, Option<Type>) {
        match self {
            CastKind::SIToF(t) | CastKind::UIToF(t) => (None, Some(t)),
            CastKind::FToSI(t) | CastKind::FToUI(t) => (Some(t), None),
            CastKind::FExt(from, to) | CastKind::FTrunc(from, to) => (Some(from), Some(to)),
            _ => (None, None),
        }
    }

    /// True if this conversion's input is a 128-bit integer.
    pub fn takes_i128(self) -> bool {
        matches!(self, CastKind::Trunc128To64)
    }

    /// True if this conversion's result is a 128-bit integer.
    pub fn returns_i128(self) -> bool {
        matches!(self, CastKind::Sext64To128 | CastKind::Zext64To128)
    }

    /// The conversion of a constant, exactly as the backend converts it, or
    /// `None` where folding could disagree with it: an `f80` side, a NaN, or
    /// a float out of the integer type's range (where `cvtt*` produces its
    /// "integer indefinite" pattern rather than a value).
    pub fn eval(self, v: Scalar) -> Option<Scalar> {
        const TWO_63: f64 = 9223372036854775808.0;
        let to_float = |ty: Type, x: f64| match ty {
            Type::F32 => Some(Scalar::Float(f64::from(x as f32))),
            Type::F64 => Some(Scalar::Float(x)),
            _ => None,
        };
        match (self, v) {
            (CastKind::SIToF(ty), Scalar::Int(i)) => match ty {
                Type::F32 => Some(Scalar::Float(f64::from(i as f32))),
                _ => to_float(ty, i as f64),
            },
            (CastKind::UIToF(ty), Scalar::Int(i)) => match ty {
                Type::F32 => Some(Scalar::Float(f64::from(i as u64 as f32))),
                _ => to_float(ty, i as u64 as f64),
            },
            (CastKind::FToSI(ty), Scalar::Float(x)) if ty != Type::F80 => {
                let t = x.trunc();
                (t >= -TWO_63 && t < TWO_63).then_some(Scalar::Int(t as i64))
            }
            (CastKind::FToUI(ty), Scalar::Float(x)) if ty != Type::F80 => {
                let t = x.trunc();
                (t >= 0.0 && t < 2.0 * TWO_63).then_some(Scalar::Int(t as u64 as i64))
            }
            (CastKind::FExt(from, to) | CastKind::FTrunc(from, to), Scalar::Float(x))
                if from != Type::F80 && !x.is_nan() =>
            {
                to_float(to, x)
            }
            (CastKind::Sext64To128, Scalar::Int(i)) => Some(Scalar::Int128(i128::from(i))),
            (CastKind::Zext64To128, Scalar::Int(i)) => Some(Scalar::Int128(i128::from(i as u64))),
            (CastKind::Trunc128To64, Scalar::Int128(i)) => Some(Scalar::Int(i as i64)),
            (_, Scalar::Int(i)) if self.float_sides() == (None, None) && !self.takes_i128() => {
                Some(Scalar::Int(self.apply(i)))
            }
            _ => None,
        }
    }
}

/// A constant as the folder evaluates it: an integer in its canonical
/// 64-bit form, a 128-bit integer, or a float (an `f32` held exactly as its
/// `f64` value).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Scalar {
    Int(i64),
    Int128(i128),
    Float(f64),
}

impl IBinOp {
    /// The operation on canonical 64-bit operands, exactly as the backend
    /// computes it whatever the operation's type (contract C4): wrapping
    /// arithmetic, shift counts masked to their low six bits, and `None`
    /// where the instruction traps (division or remainder by zero, or
    /// `i64::MIN` divided by -1).
    pub fn eval(self, a: i64, b: i64) -> Option<i64> {
        let shift = (b & 63) as u32;
        Some(match self {
            IBinOp::Add => a.wrapping_add(b),
            IBinOp::Sub => a.wrapping_sub(b),
            IBinOp::Mul => a.wrapping_mul(b),
            IBinOp::SDiv => a.checked_div(b)?,
            IBinOp::SRem => a.checked_rem(b)?,
            IBinOp::UDiv => (a as u64).checked_div(b as u64)? as i64,
            IBinOp::URem => (a as u64).checked_rem(b as u64)? as i64,
            IBinOp::And => a & b,
            IBinOp::Or => a | b,
            IBinOp::Xor => a ^ b,
            IBinOp::Shl => a << shift,
            IBinOp::AShr => a >> shift,
            IBinOp::LShr => ((a as u64) >> shift) as i64,
        })
    }

    pub fn eval_128(self, a: i128, b: i128) -> Option<i128> {
        let shift = (b & 127) as u32;
        Some(match self {
            IBinOp::Add => a.wrapping_add(b),
            IBinOp::Sub => a.wrapping_sub(b),
            IBinOp::Mul => a.wrapping_mul(b),
            IBinOp::SDiv => a.checked_div(b)?,
            IBinOp::SRem => a.checked_rem(b)?,
            IBinOp::UDiv => (a as u128).checked_div(b as u128)? as i128,
            IBinOp::URem => (a as u128).checked_rem(b as u128)? as i128,
            IBinOp::And => a & b,
            IBinOp::Or => a | b,
            IBinOp::Xor => a ^ b,
            IBinOp::Shl => a.wrapping_shl(shift),
            IBinOp::AShr => a.wrapping_shr(shift),
            IBinOp::LShr => ((a as u128).wrapping_shr(shift)) as i128,
        })
    }
}

impl IPred {
    /// The comparison of two canonical 64-bit values: the meaning both
    /// constant expressions and folded `icmp`s share.
    pub fn eval(self, a: i64, b: i64) -> bool {
        let (ua, ub) = (a as u64, b as u64);
        match self {
            IPred::Eq => a == b,
            IPred::Ne => a != b,
            IPred::SLt => a < b,
            IPred::SLe => a <= b,
            IPred::SGt => a > b,
            IPred::SGe => a >= b,
            IPred::ULt => ua < ub,
            IPred::ULe => ua <= ub,
            IPred::UGt => ua > ub,
            IPred::UGe => ua >= ub,
        }
    }

    pub fn eval_128(self, a: i128, b: i128) -> bool {
        let (ua, ub) = (a as u128, b as u128);
        match self {
            IPred::Eq => a == b,
            IPred::Ne => a != b,
            IPred::SLt => a < b,
            IPred::SLe => a <= b,
            IPred::SGt => a > b,
            IPred::SGe => a >= b,
            IPred::ULt => ua < ub,
            IPred::ULe => ua <= ub,
            IPred::UGt => ua > ub,
            IPred::UGe => ua >= ub,
        }
    }

    /// The predicate true exactly when this one is false.
    pub fn negated(self) -> IPred {
        match self {
            IPred::Eq => IPred::Ne,
            IPred::Ne => IPred::Eq,
            IPred::SLt => IPred::SGe,
            IPred::SGe => IPred::SLt,
            IPred::SLe => IPred::SGt,
            IPred::SGt => IPred::SLe,
            IPred::ULt => IPred::UGe,
            IPred::UGe => IPred::ULt,
            IPred::ULe => IPred::UGt,
            IPred::UGt => IPred::ULe,
        }
    }
}

impl FBinOp {
    /// The IEEE operation at `ty` (`f32` or `f64`, round to nearest even, as
    /// the backend's SSE instructions compute it), or `None` for `f80` or
    /// when an operand or the result is a NaN: x86 produces NaNs whose sign
    /// and payload a fold could not reproduce.
    pub fn eval(self, ty: Type, a: f64, b: f64) -> Option<f64> {
        if a.is_nan() || b.is_nan() {
            return None;
        }
        let r = match ty {
            Type::F32 => {
                let (a, b) = (a as f32, b as f32);
                f64::from(match self {
                    FBinOp::Add => a + b,
                    FBinOp::Sub => a - b,
                    FBinOp::Mul => a * b,
                    FBinOp::Div => a / b,
                })
            }
            Type::F64 => match self {
                FBinOp::Add => a + b,
                FBinOp::Sub => a - b,
                FBinOp::Mul => a * b,
                FBinOp::Div => a / b,
            },
            _ => return None,
        };
        (!r.is_nan()).then_some(r)
    }
}

impl FPred {
    /// C relational operators signal invalid on any NaN (Annex F.9.3).
    pub fn signaling(self) -> bool {
        matches!(self, Self::OLt | Self::OLe | Self::OGt | Self::OGe)
    }

    /// The comparison of two floats; a NaN compares unordered.
    pub fn eval(self, a: f64, b: f64) -> bool {
        match self {
            FPred::OEq => a == b,
            FPred::UNe => a != b,
            FPred::OLt | FPred::QLt => a < b,
            FPred::OLe | FPred::QLe => a <= b,
            FPred::OGt | FPred::QGt => a > b,
            FPred::OGe | FPred::QGe => a >= b,
            FPred::ONe => a < b || a > b,
            FPred::Uno => a.is_nan() || b.is_nan(),
        }
    }
}

/// `fneg` of a constant (a sign flip), `None` for a NaN.
pub fn eval_fneg(x: f64) -> Option<f64> {
    (!x.is_nan()).then_some(-x)
}

/// Integer signedness for narrow scalars crossing an ABI boundary (psABI §3.2.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Signedness {
    Signed,
    Unsigned,
}

/// Narrow integer widths whose upper register/slot bits depend on signedness
/// at a 64-bit ABI boundary (psABI §3.2.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NarrowInt {
    I8,
    I16,
    I32,
}

/// One non-void parameter or return slot in a language-level call signature.
/// Narrow integers (`i8`/`i16`/`i32`) always carry signedness so the ABI
/// classifier owns boundary normalization; `void` is represented by
/// `Signature.ret == None` and cannot be constructed as an `AbiParam`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AbiParam {
    ty: Type,
    sign: Option<Signedness>,
    agg: AggBytes,
    static_chain: bool,
    // an `i128` that is a `_BitInt(65..=128)`: two 8-byte limbs, so its
    // stack and `va_arg` slots are 8-aligned, not 16 (psABI §3.2.3)
    limbs: bool,
}

/// Which bytes of an aggregate's first two eightbytes hold integer or
/// pointer scalars (`int`), which SSE floating-point ones (`float`), and
/// which an x87 `long double` covers, padding included (`x87`), one bit per
/// byte: the layout facts the psABI's eightbyte classification (§3.2.3)
/// merges. Bytes beyond 16 are irrelevant to it. `complex_x87` marks a
/// `long double _Complex` value itself (class COMPLEX_X87), which a
/// structure merely containing one never is. `unaligned` marks an aggregate
/// with a scalar member off its natural alignment (a packed one), which
/// makes the whole aggregate class MEMORY.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct AggBytes {
    pub int: u16,
    pub float: u16,
    pub x87: u16,
    pub complex_x87: bool,
    pub unaligned: bool,
    // The aggregate is exactly one `_Float128` field (possibly nested
    // or inside a 1-element array): psABI passes it whole in one XMM
    // register, not eightbyte by eightbyte.
    pub float128: bool,
    // the whole aggregate is a 16-byte GNU vector: one XMM register
    pub vector16: bool,
}

impl AggBytes {
    pub const NONE: Self = Self {
        int: 0,
        float: 0,
        x87: 0,
        complex_x87: false,
        unaligned: false,
        float128: false,
        vector16: false,
    };
}

impl AbiParam {
    pub const fn narrow(width: NarrowInt, sign: Signedness) -> Self {
        let ty = match width {
            NarrowInt::I8 => Type::I8,
            NarrowInt::I16 => Type::I16,
            NarrowInt::I32 => Type::I32,
        };
        Self { ty, sign: Some(sign), ..Self::ptr() }
    }

    pub const fn signed(width: NarrowInt) -> Self {
        Self::narrow(width, Signedness::Signed)
    }

    pub const fn unsigned(width: NarrowInt) -> Self {
        Self::narrow(width, Signedness::Unsigned)
    }

    pub const fn i64() -> Self {
        Self { ty: Type::I64, ..Self::ptr() }
    }

    pub const fn ptr() -> Self {
        Self {
            ty: Type::Ptr,
            sign: None,
            agg: AggBytes::NONE,
            static_chain: false,
            limbs: false,
        }
    }

    /// A `_BitInt(65..=128)` slot: an `i128` in registers, 8-aligned in
    /// memory.
    pub const fn bitint128() -> Self {
        Self { ty: Type::I128, limbs: true, ..Self::ptr() }
    }

    /// The alignment of the slot when passed in memory.
    pub fn stack_align(self) -> usize {
        if self.limbs { 8 } else { self.ty.align() }
    }

    pub const fn static_chain() -> Self {
        Self { static_chain: true, ..Self::ptr() }
    }

    pub const fn is_static_chain(self) -> bool {
        self.static_chain
    }

    /// Construct a non-narrow, non-void slot (`i64`, `ptr`, floats, aggregates).
    /// Returns `None` for `void` or narrow integers, which require signedness.
    pub const fn wide(ty: Type) -> Option<Self> {
        match ty {
            Type::Void | Type::I8 | Type::I16 | Type::I32 => None,
            _ => Some(Self { ty, ..Self::ptr() }),
        }
    }

    /// An aggregate slot: its value travels as the address of its storage
    /// through HIR and the BB IR, and `bytes` lets the ABI classify it.
    pub const fn agg(size: usize, align: usize, bytes: AggBytes) -> Self {
        Self { ty: Type::Agg { size, align }, agg: bytes, ..Self::ptr() }
    }

    pub const fn agg_bytes(self) -> AggBytes {
        self.agg
    }

    pub const fn ty(self) -> Type {
        self.ty
    }

    pub const fn sign(self) -> Option<Signedness> {
        self.sign
    }
}

/// Language-level function or call signature shared across HIR, BB IR, and
/// ABI classification. `ret: None` denotes `void`. A `variadic` callee takes
/// further arguments after `params`, typed per call (N3220 6.5.2.2p7).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Signature {
    pub params: Vec<AbiParam>,
    pub ret: Option<AbiParam>,
    pub variadic: bool,
}

impl Signature {
    /// The signature one call site passes: the callee's fixed parameters,
    /// then its variadic arguments' (already promoted) types.
    pub fn at_call(&self, varargs: &[AbiParam]) -> Signature {
        let mut params = self.params.clone();
        params.extend_from_slice(varargs);
        Signature { params, ret: self.ret, variadic: self.variadic }
    }
}

/// Symbol linkage across a translation unit (N3220 6.2.2): external linkage
/// emits an ELF GLOBAL symbol, internal linkage (`static`) emits LOCAL.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Linkage {
    External,
    Internal,
}

/// ELF symbol visibility (`st_other & 0x3`), from GNU `visibility`
/// attributes, `#pragma GCC visibility push(...)`, or `-fvisibility=...`.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Visibility {
    #[default]
    Default,
    Hidden,
    Protected,
    Internal,
}

impl Visibility {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "default" => Some(Self::Default),
            "hidden" => Some(Self::Hidden),
            "protected" => Some(Self::Protected),
            "internal" => Some(Self::Internal),
            _ => None,
        }
    }

    pub fn asm_directive(self) -> Option<&'static str> {
        match self {
            Self::Default => None,
            Self::Hidden => Some(".hidden"),
            Self::Protected => Some(".protected"),
            Self::Internal => Some(".internal"),
        }
    }

    /// True when the symbol is guaranteed to resolve within the same DSO or
    /// executable, so non-weak references can use direct RIP-relative
    /// addressing instead of the GOT.
    pub fn is_local_to_dso(self) -> bool {
        matches!(self, Self::Hidden | Self::Internal)
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct EmissionAttrs {
    pub section: Option<String>,
    pub constructor: Option<u16>,
    pub destructor: Option<u16>,
    pub alias: Option<String>,
    pub ifunc: bool,
    pub weakref: bool,
    pub symvers: Vec<String>,
    pub retain: bool,
    pub used: bool,
    pub common: Option<bool>,
    pub tls_model: Option<TlsModel>,
    pub flatten: bool,
    pub noreturn: bool,
    pub call_readonly: bool,
    pub returns_nonnull: bool,
    pub function_align: Option<u64>,
    pub temperature: Option<FunctionTemperature>,
    pub needs_exec_stack: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FunctionTemperature {
    Hot,
    Cold,
}

// Operations whose answer depends on the caller. Member preserves the
// subobject boundary that plain pointer arithmetic would erase.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InlineOp {
    ObjectSize { mode: u8, dynamic: bool },
    Member(u64),
    VaArgPackLen(usize),
    ConstantP,
}

impl InlineOp {
    pub fn ty(self) -> Type {
        match self {
            Self::ObjectSize { .. } => Type::I64,
            Self::Member(_) => Type::Ptr,
            Self::VaArgPackLen(_) | Self::ConstantP => Type::I32,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TlsModel {
    LocalExec,
    InitialExec,
    Dynamic,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum InlineKind {
    #[default]
    None,
    Static,
    InlineOnly,
    ExternalDefinition,
}

/// One declared or defined file-scope function in a translation unit,
/// indexed by `FuncId` (N3220 6.2.7p4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FuncDecl {
    pub name: String,
    pub sig: Signature,
    // ELF binding of the symbol: `Internal` (STB_LOCAL) for internal linkage
    pub linkage: Linkage,
    // STB_WEAK: a strong definition elsewhere overrides this one, and an
    // undefined weak reference resolves to zero (GNU `weak` attribute)
    pub weak: bool,
    pub visibility: Visibility,
    pub emission: EmissionAttrs,
    pub returns_twice: bool,
    // GNU `always_inline`: every direct call in this TU is inlined, even
    // at -O0 and whatever the body would cost
    pub always_inline: bool,
    // GNU `noinline`: no direct call in this TU is ever inlined
    pub no_inline: bool,
    pub inline: InlineKind,
}

/// One 64-bit pointer relocation inside a static initializer's byte image
/// (emits `R_X86_64_64` at `offset` referencing `target + addend`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataReloc {
    pub offset: usize,
    pub target: RelocTarget,
    pub addend: i64,
}

/// The symbol a data relocation addresses: a static-storage object, a
/// function, a function's label (`&&label`), or the byte difference between
/// two labels in one function (`&&a - &&b`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RelocTarget {
    Global(GlobalId),
    Func(FuncId),
    Label(FuncId, LabelId),
    LabelDiff { func: FuncId, lhs: LabelId, rhs: LabelId, width: u8 },
}

impl RelocTarget {
    pub fn width(self) -> usize {
        match self {
            RelocTarget::Global(_) | RelocTarget::Func(_) | RelocTarget::Label(..) => 8,
            RelocTarget::LabelDiff { width, .. } => usize::from(width),
        }
    }

    /// The target's symbol name, if it exists in these tables.
    pub fn symbol<'a>(
        self,
        decls: &'a IdTable<FuncId, FuncDecl>,
        globals: &'a IdTable<GlobalId, GlobalDecl>,
    ) -> Option<&'a str> {
        match self {
            RelocTarget::Global(id) => globals.get(id).map(|g| g.name.as_str()),
            RelocTarget::Func(id)
            | RelocTarget::Label(id, _)
            | RelocTarget::LabelDiff { func: id, .. } => decls.get(id).map(|d| d.name.as_str()),
        }
    }
}

impl fmt::Display for RelocTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RelocTarget::Global(id) => write!(f, "{id}"),
            RelocTarget::Func(id) => write!(f, "{id}"),
            RelocTarget::Label(func, label) => write!(f, "{func}:{label}"),
            RelocTarget::LabelDiff { func, lhs, rhs, width } => {
                write!(f, "{func}:({lhs}-{rhs}):{width}")
            }
        }
    }
}

/// One piece of an initialized static-storage image, in address order.
/// Keeps long zero runs compact without materializing their bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DataChunk {
    Bytes(Vec<u8>),
    Zero(usize),
}

impl DataChunk {
    pub fn len(&self) -> usize {
        match self {
            DataChunk::Bytes(bytes) => bytes.len(),
            DataChunk::Zero(n) => *n,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Static-storage initializer payload: zero-filled (`.bss`, or zeroed `.rodata`
/// when read-only) or sparse byte chunks + zero runs with optional 8-byte
/// address relocations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GlobalInit {
    Zero,
    Common,
    Data { chunks: Vec<DataChunk>, relocs: Vec<DataReloc> },
}

impl GlobalInit {
    /// Wrap a flat byte slice with optional relocations as a single chunk.
    pub fn bytes(bytes: Vec<u8>, relocs: Vec<DataReloc>) -> Self {
        GlobalInit::Data { chunks: vec![DataChunk::Bytes(bytes)], relocs }
    }
}

/// One static-storage entity (file-scope object, static local, extern object,
/// or string literal), indexed by `GlobalId`. `init: None` denotes an external
/// declaration not defined in this translation unit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlobalDecl {
    pub name: String,
    pub linkage: Linkage,
    pub weak: bool,
    pub visibility: Visibility,
    pub emission: EmissionAttrs,
    pub size: usize,
    pub align: usize,
    pub readonly: bool,
    pub thread_local: bool,
    pub init: Option<GlobalInit>,
}

/// Module-level checks on static data, shared by the HIR and IR verifiers:
/// one symbol name space across functions and objects, power-of-two
/// alignment, and each defined object's image and relocations within its size.
pub fn verify_globals(
    decls: &IdTable<FuncId, FuncDecl>,
    globals: &IdTable<GlobalId, GlobalDecl>,
) -> Result<(), String> {
    let mut names: std::collections::HashSet<&str> =
        decls.values().map(|d| d.name.as_str()).collect();
    for (id, global) in globals.iter() {
        if global.name.is_empty() {
            return Err(format!("global {id} has an empty symbol name"));
        }
        if !names.insert(global.name.as_str()) {
            return Err(format!("duplicate symbol name @{}", global.name));
        }
        if !global.align.is_power_of_two() {
            return Err(format!(
                "global @{} has invalid non-power-of-two alignment {}",
                global.name, global.align
            ));
        }
        let Some(init) = &global.init else {
            continue;
        };
        // A GNU zero-size object (`int a[0];`) is defined with an empty
        // image; the byte-length check below still applies.
        let GlobalInit::Data { chunks, relocs } = init else {
            continue;
        };
        let byte_len: usize = chunks
            .iter()
            .try_fold(0usize, |acc, c| acc.checked_add(c.len()))
            .ok_or_else(|| format!("global @{} chunk lengths overflow", global.name))?;
        if byte_len != global.size {
            return Err(format!(
                "global @{} byte length {} does not match size {}",
                global.name, byte_len, global.size
            ));
        }
        for reloc in relocs {
            let width = reloc.target.width();
            if !matches!(width, 1 | 2 | 4 | 8) {
                return Err(format!(
                    "relocation at offset {} has invalid width {width} in global @{}",
                    reloc.offset, global.name
                ));
            }
            if reloc
                .offset
                .checked_add(width)
                .is_none_or(|end| end > global.size)
            {
                return Err(format!(
                    "relocation at offset {} exceeds size {} of global @{}",
                    reloc.offset, global.size, global.name
                ));
            }
            if reloc.target.symbol(decls, globals).is_none() {
                return Err(format!(
                    "relocation in global @{} references nonexistent symbol {}",
                    global.name, reloc.target
                ));
            }
            if let RelocTarget::Global(target_id) = reloc.target
                && globals.get(target_id).is_some_and(|g| g.thread_local)
            {
                return Err(format!(
                    "relocation in global @{} cannot reference thread-local symbol {}",
                    global.name, reloc.target
                ));
            }
        }
    }
    Ok(())
}

impl fmt::Display for DeclId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "d{}", self.0)
    }
}

impl fmt::Display for ObjId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "o{}", self.0)
    }
}

impl fmt::Display for FuncId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "f{}", self.0)
    }
}

impl fmt::Display for GlobalId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "g{}", self.0)
    }
}

impl fmt::Display for LabelId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "L{}", self.0)
    }
}

impl fmt::Display for LoopId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "loop{}", self.0)
    }
}

impl fmt::Display for SwitchId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "sw{}", self.0)
    }
}

impl fmt::Display for Type {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Type::Void => "void",
            Type::I8 => "i8",
            Type::I16 => "i16",
            Type::I32 => "i32",
            Type::I64 => "i64",
            Type::I128 => "i128",
            Type::F32 => "f32",
            Type::F64 => "f64",
            Type::F80 => "f80",
            Type::F128 => "f128",
            Type::F16 => "f16",
            Type::Ptr => "ptr",
            Type::Agg { size, align } => return write!(f, "agg({size}, align {align})"),
        })
    }
}

impl fmt::Display for CastKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            CastKind::Sext8 => "sext8",
            CastKind::Sext16 => "sext16",
            CastKind::Sext32 => "sext32",
            CastKind::Zext8 => "zext8",
            CastKind::Zext16 => "zext16",
            CastKind::Zext32 => "zext32",
            CastKind::Sext64To128 => "sext64to128",
            CastKind::Zext64To128 => "zext64to128",
            CastKind::Trunc128To64 => "trunc128to64",
            CastKind::SIToF(t) => return write!(f, "sitofp {t}"),
            CastKind::UIToF(t) => return write!(f, "uitofp {t}"),
            CastKind::FToSI(t) => return write!(f, "fptosi {t}"),
            CastKind::FToUI(t) => return write!(f, "fptoui {t}"),
            CastKind::FExt(from, to) => return write!(f, "fpext {from} to {to}"),
            CastKind::FTrunc(from, to) => return write!(f, "fptrunc {from} to {to}"),
        })
    }
}

impl fmt::Display for FBinOp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            FBinOp::Add => "fadd",
            FBinOp::Sub => "fsub",
            FBinOp::Mul => "fmul",
            FBinOp::Div => "fdiv",
        })
    }
}

impl fmt::Display for FPred {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            FPred::OEq => "oeq",
            FPred::UNe => "une",
            FPred::OLt => "olt",
            FPred::OLe => "ole",
            FPred::OGt => "ogt",
            FPred::OGe => "oge",
            FPred::QLt => "qlt",
            FPred::QLe => "qle",
            FPred::QGt => "qgt",
            FPred::QGe => "qge",
            FPred::ONe => "one",
            FPred::Uno => "uno",
        })
    }
}

impl fmt::Display for IBinOp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            IBinOp::Add => "add",
            IBinOp::Sub => "sub",
            IBinOp::Mul => "mul",
            IBinOp::SDiv => "sdiv",
            IBinOp::UDiv => "udiv",
            IBinOp::SRem => "srem",
            IBinOp::URem => "urem",
            IBinOp::And => "and",
            IBinOp::Or => "or",
            IBinOp::Xor => "xor",
            IBinOp::Shl => "shl",
            IBinOp::AShr => "ashr",
            IBinOp::LShr => "lshr",
        })
    }
}

impl fmt::Display for AbiParam {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.sign {
            Some(Signedness::Signed) => write!(f, "signed {}", self.ty),
            Some(Signedness::Unsigned) => write!(f, "unsigned {}", self.ty),
            None => write!(f, "{}", self.ty),
        }
    }
}

impl fmt::Display for Signature {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "(")?;
        for (i, p) in self.params.iter().enumerate() {
            if i > 0 {
                write!(f, ", ")?;
            }
            write!(f, "{p}")?;
        }
        if self.variadic {
            f.write_str(if self.params.is_empty() {
                "..."
            } else {
                ", ..."
            })?;
        }
        write!(f, ") -> ")?;
        match self.ret {
            Some(ret) => write!(f, "{ret}"),
            None => f.write_str("void"),
        }
    }
}

impl fmt::Display for FuncDecl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kw = if self.linkage == Linkage::Internal {
            "static "
        } else {
            ""
        };
        let effect = if self.returns_twice {
            "returns_twice "
        } else {
            ""
        };
        write!(f, "{kw}{effect}decl @{}{}", self.name, self.sig)
    }
}

impl fmt::Display for GlobalDecl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kw = match (&self.init, self.linkage) {
            (None, _) => "extern ",
            (Some(_), Linkage::Internal) => "static ",
            (Some(_), Linkage::External) => "",
        };
        let tls = if self.thread_local {
            "thread_local "
        } else {
            ""
        };
        let ro = if self.readonly { "const " } else { "" };
        write!(
            f,
            "{kw}{tls}{ro}global @{} (size {}, align {})",
            self.name, self.size, self.align
        )?;
        match &self.init {
            None => Ok(()),
            Some(GlobalInit::Zero) => f.write_str(" = zero"),
            Some(GlobalInit::Common) => f.write_str(" = common"),
            Some(GlobalInit::Data { chunks, relocs }) => {
                let len: usize = chunks.iter().map(DataChunk::len).sum();
                write!(f, " = bytes[{len}]")?;
                if !relocs.is_empty() {
                    write!(f, " (+{} relocs)", relocs.len())?;
                }
                Ok(())
            }
        }
    }
}

impl fmt::Display for IPred {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            IPred::Eq => "eq",
            IPred::Ne => "ne",
            IPred::SLt => "slt",
            IPred::SLe => "sle",
            IPred::SGt => "sgt",
            IPred::SGe => "sge",
            IPred::ULt => "ult",
            IPred::ULe => "ule",
            IPred::UGt => "ugt",
            IPred::UGe => "uge",
        })
    }
}

/// Encoding prefix of a string literal (C17 6.4.5, C23 6.4.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StrEnc {
    Plain,
    Utf8,
    Wide,
    Utf16,
    Utf32,
}

impl StrEnc {
    pub fn unit_bytes(self) -> usize {
        match self {
            Self::Plain | Self::Utf8 => 1,
            Self::Utf16 => 2,
            Self::Wide | Self::Utf32 => 4,
        }
    }

    pub fn decode_lossy_utf8(self, bytes: &[u8]) -> String {
        match self {
            Self::Plain | Self::Utf8 => String::from_utf8_lossy(bytes).into_owned(),
            Self::Utf16 => {
                let units: Vec<u16> = bytes
                    .chunks_exact(2)
                    .map(|c| u16::from_le_bytes([c[0], c[1]]))
                    .collect();
                String::from_utf16_lossy(&units)
            }
            Self::Wide | Self::Utf32 => bytes
                .chunks_exact(4)
                .map(|c| {
                    let v = u32::from_le_bytes([c[0], c[1], c[2], c[3]]);
                    char::from_u32(v).unwrap_or(char::REPLACEMENT_CHARACTER)
                })
                .collect(),
        }
    }
}

/// The `-std=` language mode. Per XC-5 (middle_end_design.org) it is an input
/// to the lexer, the preprocessor, and sema only: every dialect delta resolves
/// there, so nothing from HIR generation down can see which mode compiled it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LangMode {
    pub std: Std,
    // `gnu*`: GNU extensions stay available in every mode (XC-6); this only
    // changes keyword spelling and `__STRICT_ANSI__`
    pub gnu: bool,
    pub gnu_inline: bool,
}

/// The ISO C revision a mode follows; C17 is C11 plus defect fixes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Std {
    C89,
    C99,
    C11,
    C17,
    C23,
}

impl LangMode {
    pub fn new(std: Std, gnu: bool) -> Self {
        Self { std, gnu, gnu_inline: std == Std::C89 }
    }

    // Trigraphs (5.2.1.1) survive in C11/C17 but were removed in C23;
    // gcc replaces them only in the strict (non-GNU) C11/C17 modes.
    pub fn trigraphs(self) -> bool {
        !self.gnu && self.std < Std::C23
    }

    // N3220 6.10.10.2p1 and its C11/C17 counterparts
    pub fn stdc_version(self) -> Option<&'static str> {
        Some(match self.std {
            Std::C89 => return None,
            Std::C99 => "199901L",
            Std::C11 => "201112L",
            Std::C17 => "201710L",
            Std::C23 => "202311L",
        })
    }
}

// gcc 15's default mode.
impl Default for LangMode {
    fn default() -> Self {
        Self::new(Std::C23, true)
    }
}

// gcc's `-std=` spellings of the supported revisions, aliases included.
impl FromStr for LangMode {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        let (std, gnu) = match s {
            "gnu89" | "gnu90" => (Std::C89, true),
            "c89" | "c90" | "iso9899:1990" => (Std::C89, false),
            "c99" | "c9x" | "iso9899:1999" => (Std::C99, false),
            "gnu99" | "gnu9x" => (Std::C99, true),
            "c11" | "c1x" | "iso9899:2011" => (Std::C11, false),
            "c17" | "c18" | "iso9899:2017" | "iso9899:2018" => (Std::C17, false),
            "c23" | "c2x" | "iso9899:2024" => (Std::C23, false),
            "gnu11" | "gnu1x" => (Std::C11, true),
            "gnu17" | "gnu18" => (Std::C17, true),
            "gnu23" | "gnu2x" => (Std::C23, true),
            _ => {
                return Err(format!(
                    "unsupported language standard `{s}` (expected c89, c99, c11, c17, c23, gnu89, gnu99, gnu11, gnu17, or gnu23)"
                ));
            }
        };
        Ok(Self::new(std, gnu))
    }
}

/// Fast non-cryptographic hasher (FxHash) for internal compiler tables whose
/// iteration order never reaches output.
#[derive(Default)]
pub struct FxHasher {
    hash: u64,
}

impl FxHasher {
    const K: u64 = 0x517c_c1b7_2722_0a95;

    #[inline]
    fn add_to_hash(&mut self, i: u64) {
        self.hash = (self.hash.rotate_left(5) ^ i).wrapping_mul(Self::K);
    }
}

impl Hasher for FxHasher {
    #[inline]
    fn write(&mut self, mut bytes: &[u8]) {
        while let Some((&chunk, rest)) = bytes.split_first_chunk::<8>() {
            self.add_to_hash(u64::from_ne_bytes(chunk));
            bytes = rest;
        }
        if let Some((&chunk, rest)) = bytes.split_first_chunk::<4>() {
            self.add_to_hash(u64::from(u32::from_ne_bytes(chunk)));
            bytes = rest;
        }
        if let Some((&chunk, rest)) = bytes.split_first_chunk::<2>() {
            self.add_to_hash(u64::from(u16::from_ne_bytes(chunk)));
            bytes = rest;
        }
        if let Some(&b) = bytes.first() {
            self.add_to_hash(u64::from(b));
        }
    }

    #[inline]
    fn write_u8(&mut self, i: u8) {
        self.add_to_hash(u64::from(i));
    }

    #[inline]
    fn write_u16(&mut self, i: u16) {
        self.add_to_hash(u64::from(i));
    }

    #[inline]
    fn write_u32(&mut self, i: u32) {
        self.add_to_hash(u64::from(i));
    }

    #[inline]
    fn write_u64(&mut self, i: u64) {
        self.add_to_hash(i);
    }

    #[inline]
    fn write_usize(&mut self, i: usize) {
        self.add_to_hash(i as u64);
    }

    #[inline]
    fn finish(&self) -> u64 {
        self.hash
    }
}

pub type FxBuildHasher = BuildHasherDefault<FxHasher>;
pub type FxHashMap<K, V> = HashMap<K, V, FxBuildHasher>;
pub type FxHashSet<K> = HashSet<K, FxBuildHasher>;

#[derive(Debug, Clone)]
pub struct FileAsm {
    pub template: String,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AsmDir {
    Out,
    InOut,
    In,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AsmRegClass {
    AnyGpr,
    ByteGpr,
    LegacyGpr,
    Fixed(u8),
    Xmm,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AsmConstraint {
    pub dir: AsmDir,
    pub earlyclobber: bool,
    pub allow_reg: Option<AsmRegClass>,
    pub allow_mem: bool,
    pub allow_imm: bool,
    pub imm_int_only: bool,
    pub tied_to: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AsmOperandMeta {
    pub name: Option<String>,
    pub constraint: AsmConstraint,
    pub ty: Type,
    pub is_addr: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AsmClobbers {
    pub memory: bool,
    pub cc: bool,
    pub gpr_mask: u16,
    pub xmm_mask: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineAsmMeta {
    pub template: String,
    pub extended: bool,
    pub volatile: bool,
    pub inline: bool,
    pub outputs: Vec<AsmOperandMeta>,
    pub inputs: Vec<AsmOperandMeta>,
    pub clobbers: AsmClobbers,
    pub goto_labels: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    // reference bits from gcc's folding of the same expressions
    #[test]
    fn f80_arithmetic_rounds_once() {
        let bits = |x: F80| (x.sign_exp, x.mant);
        let (one, three) = (F80::from_int(false, 1), F80::from_int(false, 3));
        let tiny = F80::round(false, 1, -16445, false);
        assert_eq!(bits(one / three), (0x3FFD, 0xAAAA_AAAA_AAAA_AAAB));
        assert_eq!(
            bits(F80::from_int(false, 2) / three),
            (0x3FFE, 0xAAAA_AAAA_AAAA_AAAB)
        );
        let eps = |e| F80::round(false, 1, e, false);
        assert_eq!(bits(one + eps(-64)), (0x3FFF, 1 << 63));
        assert_eq!(bits(one + eps(-63) + eps(-64)), (0x3FFF, (1 << 63) | 2));
        assert_eq!(bits(one - eps(-64)), (0x3FFE, u64::MAX));
        assert_eq!(bits(one - eps(-16000)), (0x3FFF, 1 << 63));
        assert_eq!(bits(tiny / F80::from_int(false, 2)), (0, 0));
        assert_eq!(bits(tiny * F80::from_f64(1.5)), (0, 2));
        let zero = F80::from_int(false, 0);
        assert_eq!(bits(one / zero), (0x7FFF, 1 << 63));
        assert_eq!(bits(zero / zero), (0x7FFF, 0xC000_0000_0000_0000));
        assert_eq!(bits(-(zero / zero)), (0xFFFF, 0xC000_0000_0000_0000));
        assert_eq!(bits(-zero + zero), (0, 0));
        assert_eq!((one / three).to_float(false), 1.0 / 3.0);
        assert_eq!(
            (one + eps(-24) + eps(-60)).to_float(true),
            1.0 + 2f64.powi(-23)
        );
        assert_eq!(zero.compare(-zero), Some(std::cmp::Ordering::Equal));
        assert_eq!((zero / zero).compare(one), None);
    }

    #[test]
    fn f128_arithmetic_rounds_once() {
        let one = F128::from_int(false, 1);
        let three = F128::from_int(false, 3);
        assert_eq!(
            F128::from_f64(1.5).0,
            0x3FFF_8000_0000_0000_0000_0000_0000_0000
        );
        assert_eq!(
            (F128::from_f64(1.5) + F128::from_f64(2.25)).0,
            F128::from_f64(3.75).0
        );
        assert_eq!(
            (F128::from_f64(1.5) * F128::from_f64(2.25)).0,
            F128::from_f64(3.375).0
        );
        assert_eq!(
            (F128::from_f64(2.25) / F128::from_f64(1.5)).0,
            F128::from_f64(1.5).0
        );
        // 1/3: biased exponent 0x3FFD, fraction the repeating 01 pattern
        let mut frac = 0u128;
        for i in (0..112).step_by(2) {
            frac |= 1 << i;
        }
        assert_eq!((one / three).0, (0x3FFDu128 << 112) | frac);
        assert_eq!((one / three).to_f64(), 1.0 / 3.0);
        let tiny = F128::round(false, 1, -16494, false);
        assert_eq!(tiny.0, 1);
        assert_eq!((tiny / F128::from_int(false, 2)).0, 0);
        assert_eq!((tiny * F128::from_f64(1.5)).0, 2);
        let zero = F128::from_int(false, 0);
        assert_eq!((one / zero).0, F128::inf(false).0);
        assert_eq!((zero / zero).0, F128::NAN.0);
        assert_eq!(
            (one + zero).compare(-zero),
            Some(std::cmp::Ordering::Greater)
        );
        assert_eq!(zero.compare(-zero), Some(std::cmp::Ordering::Equal));
        assert_eq!(F128::from_f64(-2.75).trunc_i128(), Some(-2));
        assert_eq!(F128::from_f80(F80::from_f64(1.5)), F128::from_f64(1.5));
        assert_eq!(F128::from_f64(1.5).to_f80(), F80::from_f64(1.5));
        assert_eq!(F128::from_f64(0.1).to_f32(), 0.1f32);
    }

    #[test]
    fn lang_mode_spellings() {
        for (s, std, gnu) in [
            ("gnu89", Std::C89, true),
            ("gnu90", Std::C89, true),
            ("c99", Std::C99, false),
            ("gnu99", Std::C99, true),
            ("c11", Std::C11, false),
            ("iso9899:2011", Std::C11, false),
            ("c18", Std::C17, false),
            ("gnu18", Std::C17, true),
            ("c2x", Std::C23, false),
            ("gnu23", Std::C23, true),
        ] {
            assert_eq!(s.parse(), Ok(LangMode::new(std, gnu)), "{s}");
        }
        assert_eq!(LangMode::default(), "gnu23".parse().unwrap());
        for bad in ["c++17", "C11", ""] {
            assert!(bad.parse::<LangMode>().is_err(), "{bad}");
        }
    }

    #[test]
    fn id_table_assigns_dense_ids_and_iterates_in_order() {
        let mut decls: IdTable<DeclId, &str> = IdTable::new();
        assert!(decls.is_empty());
        assert_eq!(decls.len(), 0);

        let predicted0 = decls.next_id();
        let d0 = decls.push("alpha");
        let d1 = decls.push("beta");
        assert_eq!(d0, predicted0);
        assert_ne!(d0, d1);
        assert_eq!(decls.len(), 2);
        assert!(!decls.is_empty());
        assert_eq!(decls[d0], "alpha");
        assert_eq!(decls.get(d1), Some(&"beta"));

        decls[d0] = "updated";
        assert_eq!(decls[d0], "updated");
        assert_eq!(
            decls.iter().collect::<Vec<_>>(),
            vec![(d0, &"updated"), (d1, &"beta")]
        );
        assert_eq!(d0.to_string(), "d0");

        let mut funcs: IdTable<FuncId, &str> = IdTable::new();
        let f0 = funcs.push("main");
        assert_eq!(f0.to_string(), "f0");

        let mut labels: IdTable<LabelId, &str> = IdTable::new();
        let l0 = labels.push("done");
        assert_eq!(l0.to_string(), "L0");

        let mut objs: IdTable<ObjId, &str> = IdTable::new();
        let o0 = objs.push("x");
        assert_eq!(o0.to_string(), "o0");

        assert_eq!(LoopId::from_index(0).to_string(), "loop0");
        assert_eq!(SwitchId::from_index(0).to_string(), "sw0");
    }

    #[test]
    fn id_map_tracks_sparse_insertions_and_replacements() {
        let mut decls: IdTable<DeclId, ()> = IdTable::new();
        let d0 = decls.push(());
        let d1 = decls.push(());
        let d2 = decls.push(());

        let mut map: IdMap<DeclId, u32> = IdMap::new();
        assert!(!map.contains(d0));
        assert_eq!(map.get(d2), None);

        assert_eq!(map.insert(d2, 20), None);
        assert!(map.contains(d2));
        assert!(!map.contains(d0));
        assert!(!map.contains(d1));
        assert_eq!(map[d2], 20);

        assert_eq!(map.insert(d2, 25), Some(20));
        assert_eq!(map[d2], 25);
        assert_eq!(map.insert(d0, 10), None);
        assert_eq!(map[d0], 10);
    }

    #[test]
    #[should_panic(expected = "id has no entry in this side-table")]
    fn id_map_panics_on_missing_index() {
        let mut decls: IdTable<DeclId, ()> = IdTable::new();
        let d0 = decls.push(());
        let map: IdMap<DeclId, u32> = IdMap::new();
        let _ = map[d0];
    }

    #[test]
    fn abi_param_enforces_narrow_signedness_and_non_void() {
        assert_eq!(AbiParam::wide(Type::Void), None);
        assert_eq!(AbiParam::wide(Type::I8), None);
        assert_eq!(AbiParam::wide(Type::I16), None);
        assert_eq!(AbiParam::wide(Type::I32), None);
        assert_eq!(AbiParam::wide(Type::I64), Some(AbiParam::i64()));
        assert_eq!(AbiParam::wide(Type::Ptr), Some(AbiParam::ptr()));
        assert!(AbiParam::wide(Type::F64).is_some());

        let decl = FuncDecl {
            name: "ext".into(),
            sig: Signature {
                params: vec![
                    AbiParam::signed(NarrowInt::I8),
                    AbiParam::unsigned(NarrowInt::I16),
                    AbiParam::ptr(),
                ],
                ret: Some(AbiParam::unsigned(NarrowInt::I32)),
                variadic: false,
            },
            linkage: Linkage::External,
            weak: false,
            visibility: Visibility::Default,
            emission: Default::default(),
            returns_twice: false,
            always_inline: false,
            no_inline: false,
            inline: Default::default(),
        };
        assert_eq!(
            decl.to_string(),
            "decl @ext(signed i8, unsigned i16, ptr) -> unsigned i32"
        );
    }

    #[test]
    fn fx_hash_map_and_set_basic_operations() {
        let mut map: FxHashMap<String, u32> = FxHashMap::default();
        for i in 0..32u32 {
            assert_eq!(map.insert(format!("ident_{i}"), i), None);
        }
        for i in 0..32u32 {
            assert_eq!(map.get(&format!("ident_{i}")), Some(&i));
        }
        let mut set: FxHashSet<u32> = FxHashSet::default();
        assert!(set.insert(1));
        assert!(!set.insert(1));
        assert!(set.contains(&1));
        assert!(!set.contains(&2));
    }
}
