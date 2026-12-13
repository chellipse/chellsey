use std::fmt;

use crate::diagnostic::Span;
use crate::lexer::{IntLen, IntSuf};
use crate::types::{DeclId, FuncId, LabelId};

/// The sema-level C type model. Kept *language-level* and closed/small for
/// v1: qualifiers, `typeof`, etc. are resolved before a `CType` is formed.
/// This is deliberately *not* the IR type — the extensible machine-type
/// lattice lives in `ir::types` (FE-1 design update). The target's part —
/// integer widths, layout — is answered by `IntTy::bits` and
/// `CType::layout`, not by the variants.
///
/// The full base-type set is defined up front; floats are wired later.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code)]
pub enum CType {
    Void,
    Int(IntTy),
    Float,
    Double,
    Ptr(Box<CType>),
    Array(Box<CType>, Option<u64>),
    Func(Box<FuncTy>),
}

// Parameter types are stored adjusted, which is what function compatibility
// compares (6.7.6.3p14).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FuncTy {
    pub ret: CType,
    pub params: Vec<CType>,
    pub varargs: bool,
}

impl FuncTy {
    pub fn composite(&self, other: &Self) -> Option<Self> {
        if self.varargs != other.varargs || self.params.len() != other.params.len() {
            return None;
        }
        let params = self
            .params
            .iter()
            .zip(&other.params)
            .map(|(a, b)| a.composite(b));
        Some(Self {
            ret: self.ret.composite(&other.ret)?,
            params: params.collect::<Option<_>>()?,
            varargs: self.varargs,
        })
    }
}

/// The standard integer types (6.2.5p4–p8), `bool` included. Each is its own
/// type even where two share a representation: `long` and `long long`, or
/// `char` and `signed char`, are distinct (and their pointers incompatible).
/// Rank (6.3.1.1p1) belongs to the type; width to the target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntTy {
    Bool,
    Char,
    SChar,
    UChar,
    Short,
    UShort,
    Int,
    UInt,
    Long,
    ULong,
    LongLong,
    ULongLong,
}

// The target's data model, x86-64 System V (LP64): every target-dependent
// fact about the C types derives from these, `IntTy::bits`, and
// `CType::layout`.
const PLAIN_CHAR_SIGNED: bool = true;
/// `ptrdiff_t`, the type of a pointer difference (7.21).
pub const PTRDIFF: IntTy = IntTy::Long;
/// The largest object size: `ptrdiff_t` must span any object (6.5.7p10).
pub const MAX_OBJECT_SIZE: u64 = i64::MAX as u64;

impl IntTy {
    /// The integer conversion rank (6.3.1.1p1), independent of width.
    pub fn rank(self) -> u8 {
        match self {
            IntTy::Bool => 0,
            IntTy::Char | IntTy::SChar | IntTy::UChar => 1,
            IntTy::Short | IntTy::UShort => 2,
            IntTy::Int | IntTy::UInt => 3,
            IntTy::Long | IntTy::ULong => 4,
            IntTy::LongLong | IntTy::ULongLong => 5,
        }
    }

    pub fn is_signed(self) -> bool {
        match self {
            IntTy::Char => PLAIN_CHAR_SIGNED,
            IntTy::SChar | IntTy::Short | IntTy::Int | IntTy::Long | IntTy::LongLong => true,
            _ => false,
        }
    }

    /// The width of the type's representation in bits (`bool` stores its one
    /// value bit in a byte).
    pub fn bits(self) -> u32 {
        match self.rank() {
            0 | 1 => 8,
            2 => 16,
            3 => 32,
            _ => 64,
        }
    }

    /// The unsigned type of the same rank.
    pub fn to_unsigned(self) -> IntTy {
        match self {
            IntTy::Char | IntTy::SChar => IntTy::UChar,
            IntTy::Short => IntTy::UShort,
            IntTy::Int => IntTy::UInt,
            IntTy::Long => IntTy::ULong,
            IntTy::LongLong => IntTy::ULongLong,
            unsigned => unsigned,
        }
    }

    /// The smallest and largest values of the type.
    pub fn range(self) -> (i128, i128) {
        match (self, self.is_signed()) {
            (IntTy::Bool, _) => (0, 1),
            (_, true) => (-(1 << (self.bits() - 1)), (1 << (self.bits() - 1)) - 1),
            (_, false) => (0, (1 << self.bits()) - 1),
        }
    }

    /// Can this type represent every value of `other`?
    pub fn holds(self, other: IntTy) -> bool {
        let ((lo, hi), (olo, ohi)) = (self.range(), other.range());
        lo <= olo && ohi <= hi
    }

    /// The integer promotions (6.3.1.1p2): a type of rank below `int`
    /// becomes `int` if that holds all its values, else `unsigned int`.
    pub fn promote(self) -> IntTy {
        match self {
            _ if self.rank() >= IntTy::Int.rank() => self,
            _ if IntTy::Int.holds(self) => IntTy::Int,
            _ => IntTy::UInt,
        }
    }

    /// The usual arithmetic conversions (6.3.1.8p1) for two integer
    /// operands: promote both; then the higher rank wins between equal
    /// signedness, and otherwise the unsigned type unless it has the lower
    /// rank and the signed type holds all its values — falling back to the
    /// signed type's unsigned counterpart (`long long` with `unsigned long`
    /// is `unsigned long long`).
    pub fn usual_arith(a: IntTy, b: IntTy) -> IntTy {
        let (a, b) = (a.promote(), b.promote());
        if a.is_signed() == b.is_signed() {
            return if a.rank() >= b.rank() { a } else { b };
        }
        let (s, u) = if a.is_signed() { (a, b) } else { (b, a) };
        if u.rank() >= s.rank() {
            u
        } else if s.holds(u) {
            s
        } else {
            s.to_unsigned()
        }
    }

    /// The reduction of any 64-bit form to this type's width: what an
    /// arithmetic result computed wider, or a register whose upper bits are
    /// unspecified, needs to become a value of this type. (A `bool`'s low
    /// byte must already be 0 or 1 — an ABI guarantee — as nothing computes
    /// in `bool`.)
    pub fn wrap(self) -> Conv {
        match self.bits() {
            64 => Conv::Keep,
            bits => Conv::Wrap { bits, signed: self.is_signed() },
        }
    }
}

/// What converting a scalar value to another type does to its 64-bit
/// two's-complement form — the way constants are held, and integers live in
/// registers (6.3.1.2, 6.3.1.3, 6.3.2.3). `CType::conversion` decides it
/// once; runtime lowering and constant evaluation both consume it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Conv {
    // the converted value has the same form
    Keep,
    // to `bool`: 1 if the value is nonzero, else 0
    Test,
    // keep the low `bits` bits, extended per `signed`: modular for an
    // unsigned target and, as GCC defines it, for a signed one
    Wrap { bits: u32, signed: bool },
}

impl Conv {
    pub fn apply(self, v: i64) -> i64 {
        match self {
            Conv::Keep => v,
            Conv::Test => (v != 0) as i64,
            Conv::Wrap { bits, signed: true } => (v << (64 - bits)) >> (64 - bits),
            Conv::Wrap { bits, signed: false } => ((v as u64) << (64 - bits) >> (64 - bits)) as i64,
        }
    }
}

/// An object's size and alignment in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layout {
    pub size: u64,
    pub align: u64,
}

#[allow(dead_code)]
impl CType {
    pub const INT: CType = CType::Int(IntTy::Int);
    pub const BOOL: CType = CType::Int(IntTy::Bool);

    /// The object layout, or `None` for a type that has none: `void` is
    /// incomplete, unknown-bound arrays are incomplete, and functions are
    /// not objects (N3220 6.2.5). Array sizes were bounded by
    /// `MAX_OBJECT_SIZE` when the array type was formed, so this can't
    /// overflow.
    pub fn layout(&self) -> Option<Layout> {
        let scalar = |size| Some(Layout { size, align: size });
        match self {
            CType::Void | CType::Func(_) | CType::Array(_, None) => None,
            CType::Int(i) => scalar(u64::from(i.bits() / 8)),
            CType::Float => scalar(4),
            CType::Double | CType::Ptr(_) => scalar(8),
            CType::Array(elem, Some(n)) => {
                let elem = elem.layout()?;
                Some(Layout { size: elem.size * n, align: elem.align })
            }
        }
    }

    // N3220 6.2.7: compatible arrays may differ in completeness; the
    // composite retains a known bound. Qualifiers will attach per derivation
    // level, and compatibility will require equal qualifiers at each level.
    pub fn compatible(&self, other: &Self) -> bool {
        self.composite(other).is_some()
    }

    pub fn composite(&self, other: &Self) -> Option<Self> {
        match (self, other) {
            (Self::Ptr(a), Self::Ptr(b)) => Some(Self::Ptr(Box::new(a.composite(b)?))),
            (Self::Array(a, n), Self::Array(b, m)) if n.is_none() || m.is_none() || n == m => {
                Some(Self::Array(Box::new(a.composite(b)?), n.or(*m)))
            }
            (Self::Func(a), Self::Func(b)) => Some(Self::Func(Box::new(a.composite(b)?))),
            _ if self == other => Some(self.clone()),
            _ => None,
        }
    }

    /// The integer type, if this is one.
    pub fn int(&self) -> Option<IntTy> {
        match self {
            CType::Int(i) => Some(*i),
            _ => None,
        }
    }

    pub fn is_integer(&self) -> bool {
        matches!(self, CType::Int(_))
    }

    pub fn is_float(&self) -> bool {
        matches!(self, CType::Float | CType::Double)
    }

    pub fn is_pointer(&self) -> bool {
        matches!(self, CType::Ptr(_))
    }

    pub fn is_arith(&self) -> bool {
        self.is_integer() || self.is_float()
    }

    /// The conversion of a value of this type to `to`, for the pairs that
    /// have one today: integers and pointers, either way. A pointer converts
    /// as its address, an unsigned 64-bit integer; an integer converts to a
    /// pointer as its value extended to 64 bits, as GCC defines it. A
    /// conversion keeps the form exactly when `to` can represent every value
    /// of the source, or is 64 bits wide.
    pub fn conversion(&self, to: &CType) -> Option<Conv> {
        let from = match self {
            CType::Int(i) => *i,
            CType::Ptr(_) => IntTy::ULong,
            _ => return None,
        };
        match to {
            CType::Ptr(_) => Some(Conv::Keep),
            CType::Int(to) if to.holds(from) => Some(Conv::Keep),
            CType::Int(IntTy::Bool) => Some(Conv::Test),
            CType::Int(to) => Some(to.wrap()),
            _ => None,
        }
    }

    /// The referenced element type of a pointer or array, if any.
    pub fn pointee(&self) -> Option<&CType> {
        match self {
            CType::Ptr(inner) | CType::Array(inner, _) => Some(inner),
            _ => None,
        }
    }

    /// The type an expression of this type has as a *value* (6.3.2.1p3): an
    /// array decays to a pointer to its first element; anything else is
    /// itself. Sema converts every operand read to this type — only the
    /// operand of `&` (and later `sizeof`) keeps the array.
    pub fn decay(&self) -> CType {
        match self {
            CType::Array(elem, _) => CType::Ptr(elem.clone()),
            other => other.clone(),
        }
    }

    /// The integer promotions (`IntTy::promote`) on an integer type; any
    /// other type is unchanged. Applied to each operand of arithmetic, and
    /// alone for `~`/unary `-` and shift operands.
    pub fn promote(&self) -> CType {
        match self {
            CType::Int(i) => CType::Int(i.promote()),
            other => other.clone(),
        }
    }

    /// The usual arithmetic conversions (`IntTy::usual_arith`) of two
    /// integer types — the only arithmetic types with values so far.
    pub fn usual_arith(a: &CType, b: &CType) -> CType {
        match (a, b) {
            (CType::Int(a), CType::Int(b)) => CType::Int(IntTy::usual_arith(*a, *b)),
            _ => unreachable!("arithmetic on `{a}` and `{b}`: only integers have values"),
        }
    }
}

impl fmt::Display for IntTy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            IntTy::Bool => "bool",
            IntTy::Char => "char",
            IntTy::SChar => "signed char",
            IntTy::UChar => "unsigned char",
            IntTy::Short => "short",
            IntTy::UShort => "unsigned short",
            IntTy::Int => "int",
            IntTy::UInt => "unsigned int",
            IntTy::Long => "long",
            IntTy::ULong => "unsigned long",
            IntTy::LongLong => "long long",
            IntTy::ULongLong => "unsigned long long",
        })
    }
}

/// C's inside-out declarator spelling: derived types wrap the declarator
/// around the base type's name, so `int[2][3]`, `int **`, and `int (*)[3]`
/// (a pointer to an array needs the parentheses) all print as C writes them.
impl fmt::Display for CType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut decl = String::new();
        let mut ty = self;
        loop {
            match ty {
                CType::Ptr(inner) => {
                    decl.insert(0, '*');
                    if matches!(**inner, CType::Array(..)) {
                        decl = format!("({decl})");
                    }
                    ty = inner;
                }
                CType::Array(inner, n) => {
                    decl.push_str(&match n {
                        Some(n) => format!("[{n}]"),
                        None => "[]".into(),
                    });
                    ty = inner;
                }
                _ => break,
            }
        }
        match ty {
            CType::Void => f.write_str("void")?,
            CType::Int(i) => write!(f, "{i}")?,
            CType::Float => f.write_str("float")?,
            CType::Double => f.write_str("double")?,
            CType::Func(sig) => return write!(f, "{} (function)", sig.ret),
            CType::Ptr(_) | CType::Array(..) => unreachable!("peeled above"),
        }
        match decl.chars().next() {
            None => Ok(()),
            Some('[') => f.write_str(&decl),
            Some(_) => write!(f, " {decl}"),
        }
    }
}

pub struct TranslationUnit {
    pub decls: Vec<ExtDecl>,
    pub span: Span,
}

pub struct ExtDecl {
    pub kind: ExtDeclKind,
    pub span: Span,
}

/// A name-carrying AST slot across the parser -> sema boundary. The parser
/// records the source spelling (`Parsed`); sema resolves it in place to its
/// typed identity (`Resolved`) and moves the spelling into `ProgramInfo`, so
/// later stages cannot fall back to string lookup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Name<K, S = String> {
    Parsed(S),
    Resolved(K),
}

impl<K: Copy, S> Name<K, S> {
    pub fn resolved(&self) -> K {
        match self {
            Self::Resolved(id) => *id,
            Self::Parsed(_) => panic!("sema must resolve names before HIR generation"),
        }
    }

    pub fn resolve(&mut self, id: K) -> S {
        match std::mem::replace(self, Self::Resolved(id)) {
            Self::Parsed(name) => name,
            Self::Resolved(_) => panic!("name already resolved by sema"),
        }
    }
}

impl<K: Copy> Name<K, String> {
    pub fn parsed(&self) -> &str {
        match self {
            Self::Parsed(name) => name,
            Self::Resolved(_) => panic!("name already resolved by sema"),
        }
    }
}

impl<K: Copy> Name<K, Option<String>> {
    pub fn parsed(&self) -> Option<&str> {
        match self {
            Self::Parsed(name) => name.as_deref(),
            Self::Resolved(_) => panic!("name already resolved by sema"),
        }
    }
}

/// One formal parameter of a function declarator. The name is optional in both
/// prototypes and definitions (N3220 6.9.1p6); every parameter still receives a
/// `DeclId` when resolved.
pub struct Param {
    pub ty: CType,
    pub derived: Vec<Derived>,
    pub name: Name<DeclId, Option<String>>,
    pub span: Span,
}

/// One derivation a declarator applies to its base type (6.7.6), listed
/// outermost first — the order the type reads aloud: `int *a[3]` is
/// `[Array(3), Ptr]` ("array of 3 pointers to int"), `int (*p)[3]` is
/// `[Ptr, Array(3)]` ("pointer to array of 3 int"). Wherever one is parsed,
/// the base type sits beside it and sema completes the pair into one
/// `CType`: array sizes need sema's types to fold.
pub enum Derived {
    Ptr,
    Array(ArrayDim),
    // a function declarator's parameter list `(params)`
    Func { params: Vec<Param>, varargs: bool, span: Span },
}

/// One array suffix `[size]` of a declarator (6.7.6.2). The size is an
/// expression until sema folds it: whether it is an integer constant
/// expression, and its value, need sema's types. `None` is an unknown bound,
/// producing an incomplete array type (6.7.6.2).
pub struct ArrayDim {
    pub size: Option<Expr>,
    pub span: Span,
}

/// A function's return type is held as a declared type is: `ret` is the base
/// type plus `ret_derived` until sema completes it (`int (*f(void))[3]`
/// returns a pointer to an array).
#[derive(Debug)]
pub enum ExtDeclKind {
    // `ret ident(params) { body }`
    FuncDef {
        ret: CType,
        ret_derived: Vec<Derived>,
        ident: Name<FuncId>,
        params: Vec<Param>,
        varargs: bool,
        body: Stmt,
    },
    // `ret ident(params);`
    FuncDecl {
        ret: CType,
        ret_derived: Vec<Derived>,
        ident: Name<FuncId>,
        params: Vec<Param>,
        varargs: bool,
    },
}

#[derive(Debug)]
pub struct Declaration {
    pub specifiers: CType,
    pub declarators: Vec<InitDeclarator>,
}

#[derive(Debug)]
pub struct InitDeclarator {
    pub span: Span,
    pub name: Name<DeclId>,
    pub ty: DeclaredType,
    pub init: Option<Expr>,
}

#[derive(Debug)]
pub enum DeclaredType {
    Parsed(Vec<Derived>),
    Resolved(CType),
}

// Case values are integer constant expressions (6.8.4.2p3). Statements
// following a block label are siblings reached by fallthrough (6.8.2).
#[derive(Debug)]
pub enum LabelKind {
    Named(Name<LabelId>),
    Case(Expr),
    Default,
}

pub struct Stmt {
    pub kind: StmtKind,
    pub span: Span,
}

#[derive(Debug)]
pub enum StmtKind {
    Compound(Vec<Stmt>),
    Return(Option<Expr>),
    If {
        cond: Expr,
        then: Box<Stmt>,
        els: Option<Box<Stmt>>,
    },
    // structured on purpose (FE-18 / HIR-CF-1): loops are not pre-lowered
    While {
        cond: Expr,
        body: Box<Stmt>,
    },
    // `do body while (cond);` — the body runs once before the first test;
    // `continue` targets the condition (6.8.6.2).
    DoWhile {
        body: Box<Stmt>,
        cond: Expr,
    },
    // `for (init; cond; step) body` — absent clauses are None; `init` is a
    // declaration or an expression statement; an absent cond is always true.
    For {
        init: Option<Box<Stmt>>,
        cond: Option<Expr>,
        step: Option<Expr>,
        body: Box<Stmt>,
    },
    // `switch (disc) body` — kept structured (HIR-CF-3); the case/default
    // labels live inside `body` and are matched against `disc` at lowering.
    Switch {
        disc: Expr,
        body: Box<Stmt>,
    },
    // loop/switch jumps; sema checks `break` sits inside a loop or switch and
    // `continue` inside a loop.
    Break,
    Continue,
    // `goto label;` — an unconditional jump to a function-scoped label (6.8.6.1).
    Goto {
        label: Name<LabelId>,
    },
    // N3220 6.8.1–6.8.2: block labels stand alone; a labeled statement
    // outside a block owns its following statement. Named labels have
    // function scope (6.2.1p3).
    Label {
        kind: LabelKind,
        body: Option<Box<Stmt>>,
    },
    Decl(Declaration),
    // an expression evaluated for its side effects (`x = 5;`)
    Expr(Expr),
    Empty,
}

pub struct Expr {
    pub kind: ExprKind,
    /// The expression's type, computed and filled in by sema's pass 2 (§2.7:
    /// sema annotates, the middle-end consumes). `None` until then.
    pub ty: Option<CType>,
    pub span: Span,
}

#[derive(Debug)]
pub enum ExprKind {
    // The literal's own type (from its suffix) rides along in `ty`; the outer
    // `Expr.ty` slot is sema's annotation (identical here, distinct in general).
    IntLit {
        value: u64,
        ty: CType,
    },
    // a use of a declared name; sema resolves it to its ordinary-namespace id
    Ident {
        name: Name<DeclId>,
    },
    Unary {
        op: UnOp,
        expr: Box<Expr>,
    },
    Binary {
        op: BinOp,
        lhs: Box<Expr>,
        rhs: Box<Expr>,
    },
    // simple assignment `lhs = rhs`; compound assignment stays a surface node
    // of its own when it lands (HIR-EXP-3 desugars once, not the parser).
    Assign {
        lhs: Box<Expr>,
        rhs: Box<Expr>,
    },
    // `lhs op= rhs` — modify-in-place carrying the underlying binary operator
    // `op` (6.5.16.2). Lowering desugars it to a load-op-store on the lvalue's
    // slot, with `lhs` evaluated once. The lvalue can't be wrapped in a
    // `Convert`, so sema records the computation type in `comp_ty` instead:
    // the loaded value converts to it, `op` computes in it, and the result
    // converts back to the lvalue's type. (`rhs` gets an ordinary `Convert`.)
    CompoundAssign {
        op: BinOp,
        lhs: Box<Expr>,
        rhs: Box<Expr>,
        comp_ty: Option<CType>,
    },
    // `++expr` / `expr++` (6.5.3.1 / 6.5.2.4): `pre` is prefix vs postfix,
    // `inc` is `++` vs `--`. A load-op-store like compound assignment, with
    // the same sema-recorded `comp_ty`; prefix yields the new value, postfix
    // the old.
    IncDec {
        pre: bool,
        inc: bool,
        expr: Box<Expr>,
        comp_ty: Option<CType>,
    },
    // `lhs , rhs` (6.5.17): evaluate `lhs` for its side effects and discard
    // it (a sequence point follows), then the result is `rhs`.
    Comma {
        lhs: Box<Expr>,
        rhs: Box<Expr>,
    },
    // `cond ? then : els` — only the taken arm evaluates (6.5.15)
    Cond {
        cond: Box<Expr>,
        then: Box<Expr>,
        els: Box<Expr>,
    },
    // `callee(args)` — a direct call to a named function (6.5.2.2); calls
    // through a function-pointer expression are a later item.
    Call {
        callee: Name<FuncId>,
        args: Vec<Expr>,
    },
    // `(ty) expr` — an explicit conversion (6.5.4); lowering feeds it through
    // the same conversion engine as the implicit ones. The type name is held
    // as a declared type is (`ty` + `derived`, completed by sema).
    Cast {
        ty: CType,
        derived: Vec<Derived>,
        expr: Box<Expr>,
    },
    // an implicit conversion (6.3) of `expr` to this node's `Expr.ty`. Never
    // parsed: sema inserts one wherever C converts a value without a cast
    // (promotions, the usual arithmetic conversions, as-if-by-assignment, ...),
    // so no later stage decides a conversion of its own.
    Convert {
        expr: Box<Expr>,
    },
    // `&expr` — the address of an lvalue (6.5.3.2); typed pointer-to-operand.
    AddrOf {
        expr: Box<Expr>,
    },
    // `*expr` — dereference (6.5.3.2): an lvalue designating the pointed-to
    // object; reads load through the pointer, assignment stores through it.
    Deref {
        expr: Box<Expr>,
    },
}

/// Binary operators (FE-19). The full set is defined; only `+ - * / %` are
/// wired through sema/lowering in v1, the rest are clean TBD diagnostics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Shl,
    Shr,
    Lt,
    Gt,
    Le,
    Ge,
    Eq,
    Ne,
    BitAnd,
    BitOr,
    BitXor,
    LogAnd,
    LogOr,
}

impl fmt::Display for BinOp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            BinOp::Add => "+",
            BinOp::Sub => "-",
            BinOp::Mul => "*",
            BinOp::Div => "/",
            BinOp::Rem => "%",
            BinOp::Shl => "<<",
            BinOp::Shr => ">>",
            BinOp::Lt => "<",
            BinOp::Gt => ">",
            BinOp::Le => "<=",
            BinOp::Ge => ">=",
            BinOp::Eq => "==",
            BinOp::Ne => "!=",
            BinOp::BitAnd => "&",
            BinOp::BitOr => "|",
            BinOp::BitXor => "^",
            BinOp::LogAnd => "&&",
            BinOp::LogOr => "||",
        })
    }
}

/// Prefix operators that fold into a `Unary` node (FE-19). `*`/`&`/`++`/`--`
/// are distinct node kinds (`Deref`/`AddrOf`/`IncDec`), not `UnOp`s.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnOp {
    Neg,
    Not,
    BitNot,
}

// Debug for the span-carrying nodes is manual for one reason: the dumps skip
// the `span` field (as `Token`'s Debug does) — offsets are noise next to the
// tree structure.
impl fmt::Debug for TranslationUnit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TranslationUnit")
            .field("decls", &self.decls)
            .finish()
    }
}

impl fmt::Debug for ExtDecl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ExtDecl").field("kind", &self.kind).finish()
    }
}

impl fmt::Debug for Param {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Param")
            .field("ty", &self.ty)
            .field("derived", &self.derived)
            .field("name", &self.name)
            .finish()
    }
}

impl fmt::Debug for Derived {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Derived::Ptr => f.write_str("Ptr"),
            Derived::Array(dim) => f.debug_tuple("Array").field(dim).finish(),
            Derived::Func { params, varargs, .. } => f
                .debug_struct("Func")
                .field("params", params)
                .field("varargs", varargs)
                .finish(),
        }
    }
}

impl fmt::Debug for ArrayDim {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ArrayDim")
            .field("size", &self.size)
            .finish()
    }
}

impl fmt::Debug for Stmt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Stmt").field("kind", &self.kind).finish()
    }
}

impl fmt::Debug for Expr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Expr")
            .field("kind", &self.kind)
            .field("ty", &self.ty)
            .finish()
    }
}

/// Pick the type of an integer literal from its value, suffix, and base
/// (6.4.4.1p6): the constant takes the first type in a candidate list that
/// can represent it. The list starts at the suffixed rank; an unsuffixed
/// decimal constant tries only signed types, while octal/hex/binary
/// constants try each rank's unsigned type after its signed one, and a `u`
/// suffix only unsigned types. `None` when no candidate fits — a decimal
/// constant past `LLONG_MAX`, which GCC types as its `__int128` extension.
pub fn int_lit(value: u64, suf: IntSuf, decimal: bool) -> Option<ExprKind> {
    let ranks: &[(IntTy, IntTy)] = match suf.len {
        IntLen::Int => &[
            (IntTy::Int, IntTy::UInt),
            (IntTy::Long, IntTy::ULong),
            (IntTy::LongLong, IntTy::ULongLong),
        ],
        IntLen::Long => &[
            (IntTy::Long, IntTy::ULong),
            (IntTy::LongLong, IntTy::ULongLong),
        ],
        IntLen::LongLong => &[(IntTy::LongLong, IntTy::ULongLong)],
    };
    let mut cands = ranks
        .iter()
        .flat_map(|&(s, u)| match (suf.unsigned, decimal) {
            (true, _) => vec![u],
            (false, true) => vec![s],
            (false, false) => vec![s, u],
        });
    let ty = cands.find(|t| value as i128 <= t.range().1)?;
    Some(ExprKind::IntLit { value, ty: CType::Int(ty) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use IntTy::*;

    #[test]
    fn array_composites_preserve_bounds_and_element_identity() {
        let array = |n| CType::Array(Box::new(CType::INT), n);
        assert!(array(None).layout().is_none());
        assert_eq!(array(None).composite(&array(Some(3))), Some(array(Some(3))));
        assert_eq!(array(Some(3)).composite(&array(None)), Some(array(Some(3))));
        assert!(!array(Some(3)).compatible(&array(Some(4))));
        let chars = CType::Array(Box::new(CType::Int(Char)), None);
        let signed_chars = CType::Array(Box::new(CType::Int(SChar)), None);
        assert!(!chars.compatible(&signed_chars));
        let ptr = |n| CType::Ptr(Box::new(array(n)));
        assert_eq!(ptr(None).composite(&ptr(Some(3))), Some(ptr(Some(3))));
    }

    #[test]
    fn function_composites_merge_returns_and_parameters() {
        let ptr = |n| CType::Ptr(Box::new(CType::Array(Box::new(CType::INT), n)));
        let a = FuncTy { ret: ptr(None), params: vec![ptr(Some(3))], varargs: false };
        let b = FuncTy { ret: ptr(Some(4)), params: vec![ptr(None)], varargs: false };
        let c = a.composite(&b).unwrap();
        assert_eq!(c.ret, ptr(Some(4)));
        assert_eq!(c.params, vec![ptr(Some(3))]);
        assert_eq!(a.composite(&b), b.composite(&a));
        assert!(c.composite(&FuncTy { ret: ptr(Some(5)), ..b }).is_none());
    }

    #[test]
    fn usual_arith_follows_rank_then_representability() {
        assert_eq!(IntTy::usual_arith(Char, UChar), Int);
        assert_eq!(IntTy::usual_arith(Int, UInt), UInt);
        assert_eq!(IntTy::usual_arith(Long, UInt), Long);
        assert_eq!(IntTy::usual_arith(Long, ULong), ULong);
        assert_eq!(IntTy::usual_arith(Long, LongLong), LongLong);
        // `long long` can't hold every `unsigned long`, though ranked higher
        assert_eq!(IntTy::usual_arith(LongLong, ULong), ULongLong);
        assert_eq!(IntTy::usual_arith(ULongLong, Long), ULongLong);
    }

    #[test]
    fn conversions_keep_only_representable_values() {
        let conv = |a: IntTy, b: IntTy| CType::Int(a).conversion(&CType::Int(b)).unwrap();
        assert_eq!(conv(UInt, Long), Conv::Keep);
        assert_eq!(conv(SChar, Int), Conv::Keep);
        // a signed source widening to an unsigned target still changes value
        assert_eq!(conv(SChar, UShort), Conv::Wrap { bits: 16, signed: false });
        assert_eq!(conv(Int, UInt), Conv::Wrap { bits: 32, signed: false });
        assert_eq!(conv(Int, ULong), Conv::Keep);
        assert_eq!(conv(Long, Int), Conv::Wrap { bits: 32, signed: true });
        assert_eq!(conv(Int, Bool), Conv::Test);
        assert_eq!(conv(SChar, UShort).apply(-1), 65535);
        assert_eq!(conv(Long, Int).apply(1 << 32 | 7), 7);

        let ptr = CType::Ptr(Box::new(CType::INT));
        assert_eq!(ptr.conversion(&CType::BOOL), Some(Conv::Test));
        assert_eq!(ptr.conversion(&CType::Int(Int)), Some(Int.wrap()));
        assert_eq!(CType::Int(Int).conversion(&ptr), Some(Conv::Keep));
        assert_eq!(CType::Void.conversion(&CType::INT), None);
    }

    #[test]
    fn literals_take_the_first_fitting_candidate() {
        let ty = |value, unsigned, len, decimal| {
            let lit = int_lit(value, IntSuf { unsigned, len }, decimal);
            match lit {
                Some(ExprKind::IntLit { ty, .. }) => ty.int(),
                _ => None,
            }
        };
        assert_eq!(ty(1, false, IntLen::Int, true), Some(Int));
        assert_eq!(ty(0xFFFF_FFFF, false, IntLen::Int, false), Some(UInt));
        assert_eq!(ty(0xFFFF_FFFF, false, IntLen::Int, true), Some(Long));
        assert_eq!(ty(1, false, IntLen::LongLong, true), Some(LongLong));
        assert_eq!(ty(1, true, IntLen::Long, true), Some(ULong));
        assert_eq!(ty(1, true, IntLen::LongLong, true), Some(ULongLong));
        assert_eq!(ty(u64::MAX, false, IntLen::Int, false), Some(ULong));
        let max = u64::MAX;
        assert_eq!(ty(max, false, IntLen::LongLong, false), Some(ULongLong));
        assert_eq!(ty(u64::MAX, false, IntLen::Int, true), None);
    }
}
