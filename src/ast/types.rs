use std::fmt;

use crate::diagnostic::Span;
use crate::lexer::{IntLen, IntSuf};

/// The sema-level C type model (x86-64 System V layout). Kept *language-level*
/// and closed/small for v1: qualifiers, `typeof`, etc. are resolved before a
/// `CType` is formed. This is deliberately *not* the IR type — the extensible
/// machine-type lattice lives in `ir::types` (FE-1 design update).
///
/// The full base-type set is defined up front; the parser only builds the
/// variants it can lower today (`int`/`void`, plus the integer variants the
/// literal-suffix machinery produces), and the rest are wired incrementally.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code)]
pub enum CType {
    Void,
    Bool,
    Char { signed: bool },
    Short { signed: bool },
    // `long` == `long long` == 8 bytes in this model.
    Int { signed: bool },
    Long { signed: bool },
    Float,
    Double,
    Ptr(Box<CType>),
    Array(Box<CType>, usize),
}

#[allow(dead_code)]
impl CType {
    pub const INT: CType = CType::Int { signed: true };
    pub const CHAR: CType = CType::Char { signed: true };
    pub const LONG: CType = CType::Long { signed: true };
    pub const ULONG: CType = CType::Long { signed: false };

    /// Size in bytes (System V x86-64).
    pub fn size(&self) -> usize {
        match self {
            CType::Void => 0,
            CType::Bool | CType::Char { .. } => 1,
            CType::Short { .. } => 2,
            CType::Int { .. } | CType::Float => 4,
            CType::Long { .. } | CType::Double | CType::Ptr(_) => 8,
            CType::Array(elem, n) => elem.size() * n,
        }
    }

    /// Alignment in bytes: a scalar aligns to its size; an array aligns to its
    /// element's alignment.
    pub fn align(&self) -> usize {
        match self {
            CType::Array(elem, _) => elem.align(),
            other => other.size().max(1),
        }
    }

    pub fn is_integer(&self) -> bool {
        matches!(
            self,
            CType::Bool
                | CType::Char { .. }
                | CType::Short { .. }
                | CType::Int { .. }
                | CType::Long { .. }
        )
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

    /// Signedness of an integer type; non-integers (and `bool`) report `false`.
    pub fn is_signed(&self) -> bool {
        match self {
            CType::Char { signed }
            | CType::Short { signed }
            | CType::Int { signed }
            | CType::Long { signed } => *signed,
            _ => false,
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

    /// The integer promotions (6.3.1.1p2): types of rank below `int` promote
    /// to `int` (every value of `bool`/`char`/`short` fits). Applied to each
    /// operand of arithmetic, and alone for `~`/unary `-` and shift operands.
    pub fn promote(&self) -> CType {
        match self {
            CType::Bool | CType::Char { .. } | CType::Short { .. } => CType::INT,
            other => other.clone(),
        }
    }

    /// The usual arithmetic conversions (6.3.1.8) for two integer operands:
    /// promote both, then the common type is the higher rank; at equal rank
    /// with mixed signedness the unsigned type wins. (`long` is 8 bytes and
    /// `int` 4 in this model, so a signed `long` represents every `unsigned
    /// int` — the mixed-rank case never needs the unsigned-of-higher fallback.)
    pub fn usual_arith(a: &CType, b: &CType) -> CType {
        let (a, b) = (a.promote(), b.promote());
        if a == b {
            return a;
        }
        let long = |t: &CType| matches!(t, CType::Long { .. });
        match (long(&a), long(&b)) {
            (true, false) => a,
            (false, true) => b,
            // equal rank, signedness differs (equal types returned above)
            (false, false) => CType::Int { signed: false },
            (true, true) => CType::Long { signed: false },
        }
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
                    decl.push_str(&format!("[{n}]"));
                    ty = inner;
                }
                _ => break,
            }
        }
        f.write_str(match ty {
            CType::Void => "void",
            CType::Bool => "bool",
            CType::Char { signed: true } => "char",
            CType::Char { signed: false } => "unsigned char",
            CType::Short { signed: true } => "short",
            CType::Short { signed: false } => "unsigned short",
            CType::Int { signed: true } => "int",
            CType::Int { signed: false } => "unsigned int",
            CType::Long { signed: true } => "long",
            CType::Long { signed: false } => "unsigned long",
            CType::Float => "float",
            CType::Double => "double",
            CType::Ptr(_) | CType::Array(..) => unreachable!("peeled above"),
        })?;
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

/// One formal parameter of a function declarator. The name is optional in a
/// prototype (`int f(int);`); sema requires it in a definition. `ty` and
/// `derived` are a declared type as `StmtKind::Decl` holds them.
pub struct Param {
    pub ty: CType,
    pub derived: Vec<Derived>,
    pub name: Option<String>,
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
/// expression, and its value, need sema's types. `None` is the `[]` that only
/// a parameter's outermost derivation may have.
pub struct ArrayDim {
    pub size: Option<Expr>,
    pub span: Span,
}

/// A function's return type is held as a declared type is: `ret` is the base
/// type plus `ret_derived` until sema completes it (`int (*f(void))[3]`
/// returns a pointer to an array).
#[derive(Debug)]
pub enum ExtDeclKind {
    /// `ret ident(params) { body }`
    FuncDef {
        ret: CType,
        ret_derived: Vec<Derived>,
        ident: String,
        params: Vec<Param>,
        varargs: bool,
        body: Stmt,
    },
    /// `ret ident(params);`
    FuncDecl {
        ret: CType,
        ret_derived: Vec<Derived>,
        ident: String,
        params: Vec<Param>,
        varargs: bool,
    },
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
    // `case value: body` — a labeled statement; `value` is an integer constant
    // expression. Multiple statements after it are siblings reached by fallthrough.
    Case {
        value: Expr,
        body: Box<Stmt>,
    },
    // `default: body` — the switch's fall-through target when no case matches.
    Default {
        body: Box<Stmt>,
    },
    // loop/switch jumps; sema checks `break` sits inside a loop or switch and
    // `continue` inside a loop.
    Break,
    Continue,
    // `goto label;` — an unconditional jump to a function-scoped label (6.8.6.1).
    Goto {
        label: String,
    },
    // `label: body` — a labeled statement; the label has function scope and may
    // be the target of a `goto` that appears before it (a forward jump).
    Label {
        name: String,
        body: Box<Stmt>,
    },
    // `ty name [= init];` — one declarator per declaration in this subset
    // (FE-16's declarator lists widen this to a `Vec` later). The parser
    // leaves `ty` the specifiers' base type and the declarator's derivations
    // in `derived`; sema completes them into `ty`, the declared type from
    // then on, and empties `derived`.
    Decl {
        ty: CType,
        derived: Vec<Derived>,
        name: String,
        init: Option<Expr>,
    },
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
    // a use of a declared name; sema checks that it resolves
    Ident {
        name: String,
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
        callee: String,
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
/// (6.4.4.1): the constant takes the first type in a candidate list that can
/// represent it. The list begins at the suffixed rank; a decimal constant
/// holds only signed types, while octal/hex/binary constants also admit the
/// unsigned types once the value overflows the signed one. `long` and `long
/// long` share one 8-byte model, so each rank contributes a single candidate.
pub fn int_lit(value: u64, suf: IntSuf, decimal: bool) -> ExprKind {
    const INT_MAX: u64 = i32::MAX as u64;
    const UINT_MAX: u64 = u32::MAX as u64;
    const LONG_MAX: u64 = i64::MAX as u64;

    let int = CType::Int { signed: true };
    let uint = CType::Int { signed: false };
    let long = CType::Long { signed: true };
    let ulong = CType::Long { signed: false };

    // (type, largest value it represents), in ascending preference order.
    let mut cands: Vec<(CType, u64)> = Vec::new();
    match (suf.unsigned, suf.len) {
        (true, IntLen::Int) => {
            cands.push((uint, UINT_MAX));
            cands.push((ulong, u64::MAX));
        }
        (true, _) => cands.push((ulong, u64::MAX)),
        (false, IntLen::Int) => {
            cands.push((int, INT_MAX));
            if !decimal {
                cands.push((uint, UINT_MAX));
            }
            cands.push((long, LONG_MAX));
            if !decimal {
                cands.push((ulong, u64::MAX));
            }
        }
        (false, _) => {
            cands.push((long, LONG_MAX));
            if !decimal {
                cands.push((ulong, u64::MAX));
            }
        }
    }

    // A decimal constant past LONG_MAX exhausts its signed-only list; C leaves
    // it untyped, and like gcc we take unsigned long.
    let ty = cands
        .into_iter()
        .find(|(_, max)| value <= *max)
        .map(|(t, _)| t)
        .unwrap_or(CType::Long { signed: false });
    ExprKind::IntLit { value, ty }
}
