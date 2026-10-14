use std::collections::{HashMap, HashSet};

use anyhow::anyhow;

use crate::ast::{
    BinOp, CType, Expr, ExprKind, ExtDecl, ExtDeclKind, Param, Stmt, StmtKind, TranslationUnit,
    UnOp,
};
use crate::diagnostic::Error;

type Result<T> = std::result::Result<T, Error>;

/// A function's signature — the unit of the frontend→middle-end contract.
#[derive(Debug)]
pub struct FuncSig {
    pub ret: CType,
    pub params: Vec<CType>,
    pub varargs: bool,
    pub defined: bool,
}

/// The symbol tables sema hands to the middle-end (§1: the AST is frozen after
/// this, and lowering is a pure consumer of it).
#[derive(Debug, Default)]
pub struct ProgramInfo {
    pub funcs: HashMap<String, FuncSig>,
    pub globals: HashMap<String, CType>,
}

#[derive(Default)]
pub struct Sema {
    info: ProgramInfo,
    // The block-scope stack of the function being checked, innermost last.
    // Each scope maps a declared name to its type (6.2.1).
    scopes: Vec<HashMap<String, CType>>,
    // How many loop bodies enclose the statement being checked; gates
    // `continue` and (with `switches`) `break` (6.8.6.2/3).
    loop_depth: u32,
    // The enclosing `switch` statements, innermost last; gates `case`/`default`
    // and detects duplicate cases and multiple defaults (6.8.4.2).
    switches: Vec<SwitchAcc>,
    // Every label defined in the current function (function scope, 6.2.1p3),
    // gathered before the body walk so a forward `goto` resolves.
    labels: HashSet<String>,
}

// Per-switch accumulator: the promoted controlling type the case labels
// convert to, the converted case values seen so far (for duplicate
// detection), and whether a `default` label has appeared.
struct SwitchAcc {
    ty: CType,
    values: HashSet<i64>,
    has_default: bool,
}

impl Sema {
    pub fn new() -> Self {
        Self::default()
    }

    /// Two passes over the (frozen-after-this) translation unit:
    /// * pass 1 collects file-scope signatures into `ProgramInfo`;
    /// * pass 2 walks each body, annotating every `Expr`'s `ty` (§2.7) and
    ///   diagnosing the out-of-subset constructs.
    ///
    /// Pass 2 mutates the AST's `ty` slots, so `unit` is taken by `&mut`.
    pub fn analyze(mut self, unit: &mut TranslationUnit) -> Result<ProgramInfo> {
        for decl in &unit.decls {
            self.collect(decl)?;
        }
        for decl in &mut unit.decls {
            if let ExtDeclKind::FuncDef { ret, params, body, .. } = &mut decl.kind {
                // `ret` is not touched by the walk, so this split borrow is fine.
                let ret = ret.clone();
                // A fresh function scope, populated by the parameters (6.2.1:
                // they share the body's outermost scope).
                self.scopes.clear();
                self.scopes.push(HashMap::new());
                self.declare_params(params)?;
                self.loop_depth = 0;
                self.labels.clear();
                self.collect_labels(body)?;
                self.check_stmt(body, &ret)?;
            }
        }
        Ok(self.info)
    }

    // ----- pass 1: signature collection ------------------------------------

    fn collect(&mut self, decl: &ExtDecl) -> Result<()> {
        let (ret, ident, params, varargs, defined) = match &decl.kind {
            ExtDeclKind::FuncDef { ret, ident, params, varargs, .. } => {
                (ret, ident, params, *varargs, true)
            }
            ExtDeclKind::FuncDecl { ret, ident, params, varargs } => {
                (ret, ident, params, *varargs, false)
            }
        };

        // Current subset: the integer family. Floats are the next widening
        // (TBD).
        if !supported_scalar(ret) {
            return Err(decl
                .span
                .clone()
                .into_error(anyhow!("`{ret}` functions are not yet supported (TBD)")));
        }
        for p in params {
            if !supported_scalar(&p.ty) {
                return Err(p
                    .span
                    .clone()
                    .into_error(anyhow!("`{}` parameters are not yet supported (TBD)", p.ty)));
            }
        }
        // v1 passes every argument in a register (SysV: rdi..r9).
        if params.len() > 6 {
            return Err(decl.span.clone().into_error(anyhow!(
                "more than 6 parameters are not yet supported (TBD)"
            )));
        }

        let param_tys: Vec<CType> = params.iter().map(|p| p.ty.clone()).collect();
        let sig = FuncSig { ret: ret.clone(), params: param_tys, varargs, defined };

        match self.info.funcs.get_mut(ident) {
            None => {
                self.info.funcs.insert(ident.clone(), sig);
            }
            Some(prev) => {
                if prev.ret != sig.ret || prev.params != sig.params || prev.varargs != sig.varargs {
                    return Err(decl
                        .span
                        .clone()
                        .into_error(anyhow!("conflicting declaration of `{ident}`")));
                }
                if defined {
                    if prev.defined {
                        return Err(decl
                            .span
                            .clone()
                            .into_error(anyhow!("redefinition of `{ident}`")));
                    }
                    prev.defined = true;
                }
            }
        }
        Ok(())
    }

    // ----- pass 2: type annotation + subset legality -----------------------

    /// Enter a definition's parameters into the function scope. A definition
    /// (unlike a prototype) must name every parameter (6.9.1p5).
    fn declare_params(&mut self, params: &[Param]) -> Result<()> {
        for p in params {
            let Some(name) = &p.name else {
                return Err(p
                    .span
                    .clone()
                    .into_error(anyhow!("parameter name omitted in a function definition")));
            };
            let scope = self.scopes.last_mut().unwrap();
            if scope.insert(name.clone(), p.ty.clone()).is_some() {
                return Err(p
                    .span
                    .clone()
                    .into_error(anyhow!("redeclaration of parameter `{name}`")));
            }
        }
        Ok(())
    }

    /// Resolve a name against the scope stack, innermost scope first.
    fn lookup(&self, name: &str) -> Option<&CType> {
        self.scopes.iter().rev().find_map(|s| s.get(name))
    }

    /// Gather every label in a function body (labels have function scope, not
    /// block scope — 6.2.1p3), erroring on a redefinition. Run before the body
    /// walk so a `goto` to a not-yet-seen label resolves.
    fn collect_labels(&mut self, stmt: &Stmt) -> Result<()> {
        match &stmt.kind {
            StmtKind::Label { name, body } => {
                if !self.labels.insert(name.clone()) {
                    return Err(stmt
                        .span
                        .clone()
                        .into_error(anyhow!("redefinition of label `{name}`")));
                }
                self.collect_labels(body)
            }
            StmtKind::Compound(stmts) => {
                for s in stmts {
                    self.collect_labels(s)?;
                }
                Ok(())
            }
            StmtKind::If { then, els, .. } => {
                self.collect_labels(then)?;
                if let Some(els) = els {
                    self.collect_labels(els)?;
                }
                Ok(())
            }
            StmtKind::While { body, .. }
            | StmtKind::DoWhile { body, .. }
            | StmtKind::Switch { body, .. }
            | StmtKind::Case { body, .. }
            | StmtKind::Default { body } => self.collect_labels(body),
            StmtKind::For { init, body, .. } => {
                if let Some(init) = init {
                    self.collect_labels(init)?;
                }
                self.collect_labels(body)
            }
            _ => Ok(()),
        }
    }

    fn check_stmt(&mut self, stmt: &mut Stmt, ret: &CType) -> Result<()> {
        match &mut stmt.kind {
            StmtKind::Compound(stmts) => {
                // a block opens a scope; its declarations vanish at the `}`
                self.scopes.push(HashMap::new());
                for s in stmts {
                    self.check_stmt(s, ret)?;
                }
                self.scopes.pop();
                Ok(())
            }
            StmtKind::Decl { ty, name, init } => {
                // Current subset: the integer family and pointers into it.
                if !supported_scalar(ty) {
                    return Err(stmt
                        .span
                        .clone()
                        .into_error(anyhow!("`{ty}` locals are not yet supported (TBD)")));
                }
                let scope = self.scopes.last_mut().unwrap();
                if scope.insert(name.clone(), ty.clone()).is_some() {
                    return Err(stmt
                        .span
                        .clone()
                        .into_error(anyhow!("redeclaration of `{name}`")));
                }
                // The name is in scope for its own initializer (6.2.1p7), so
                // `int x = x;` resolves — to the uninitialized `x` — as C says.
                if let Some(init) = init {
                    self.check_expr(init)?;
                    // initialization converts as assignment does (6.7.10p12)
                    check_assign(ty, init)?;
                }
                Ok(())
            }
            StmtKind::Expr(expr) => self.check_expr(expr),
            StmtKind::If { cond, then, els } => {
                self.check_expr(cond)?;
                self.check_stmt(then, ret)?;
                if let Some(els) = els {
                    self.check_stmt(els, ret)?;
                }
                Ok(())
            }
            StmtKind::While { cond, body } => {
                self.check_expr(cond)?;
                self.loop_depth += 1;
                self.check_stmt(body, ret)?;
                self.loop_depth -= 1;
                Ok(())
            }
            StmtKind::DoWhile { body, cond } => {
                // Body first (it always runs once), then the controlling
                // expression, which lives in the enclosing scope.
                self.loop_depth += 1;
                self.check_stmt(body, ret)?;
                self.loop_depth -= 1;
                self.check_expr(cond)?;
                Ok(())
            }
            StmtKind::For { init, cond, step, body } => {
                // The for clause opens a scope enclosing cond, step, and body
                // (6.8.5.3); the body's own block still nests inside it.
                self.scopes.push(HashMap::new());
                if let Some(init) = init {
                    self.check_stmt(init, ret)?;
                }
                if let Some(cond) = cond {
                    self.check_expr(cond)?;
                }
                if let Some(step) = step {
                    self.check_expr(step)?;
                }
                self.loop_depth += 1;
                self.check_stmt(body, ret)?;
                self.loop_depth -= 1;
                self.scopes.pop();
                Ok(())
            }
            StmtKind::Switch { disc, body } => {
                // The controlling expression must have integer type (6.8.4.2p1);
                // `case`/`default` inside register against this switch.
                self.check_expr(disc)?;
                let ty = disc.ty.as_ref().expect("just annotated");
                if !ty.is_integer() {
                    return Err(disc
                        .span
                        .clone()
                        .into_error(anyhow!("switch quantity is not an integer")));
                }
                self.switches.push(SwitchAcc {
                    ty: ty.promote(),
                    values: HashSet::new(),
                    has_default: false,
                });
                self.check_stmt(body, ret)?;
                self.switches.pop();
                Ok(())
            }
            StmtKind::Case { value, body } => {
                if self.switches.is_empty() {
                    return Err(stmt
                        .span
                        .clone()
                        .into_error(anyhow!("`case` label not within a switch")));
                }
                // The label must be an integer constant expression (6.8.4.2).
                let Some(v) = const_eval_int(value)? else {
                    return Err(value
                        .span
                        .clone()
                        .into_error(anyhow!("case label is not an integer constant expression")));
                };
                self.check_expr(value)?;
                // labels are distinct after conversion to the promoted
                // controlling type (6.8.4.2p3), the type they dispatch in
                let acc = self.switches.last_mut().unwrap();
                let v = convert_const(v, &acc.ty);
                if !acc.values.insert(v) {
                    return Err(value
                        .span
                        .clone()
                        .into_error(anyhow!("duplicate case value `{v}`")));
                }
                self.check_stmt(body, ret)
            }
            StmtKind::Default { body } => {
                let Some(acc) = self.switches.last_mut() else {
                    return Err(stmt
                        .span
                        .clone()
                        .into_error(anyhow!("`default` label not within a switch")));
                };
                if acc.has_default {
                    return Err(stmt
                        .span
                        .clone()
                        .into_error(anyhow!("multiple `default` labels in one switch")));
                }
                acc.has_default = true;
                self.check_stmt(body, ret)
            }
            StmtKind::Break => {
                if self.loop_depth == 0 && self.switches.is_empty() {
                    return Err(stmt
                        .span
                        .clone()
                        .into_error(anyhow!("`break` is not inside a loop or switch")));
                }
                Ok(())
            }
            StmtKind::Continue => {
                if self.loop_depth == 0 {
                    return Err(stmt
                        .span
                        .clone()
                        .into_error(anyhow!("`continue` is not inside a loop")));
                }
                Ok(())
            }
            StmtKind::Goto { label } => {
                if !self.labels.contains(label) {
                    return Err(stmt
                        .span
                        .clone()
                        .into_error(anyhow!("use of undeclared label `{label}`")));
                }
                Ok(())
            }
            StmtKind::Label { body, .. } => {
                // The label name was gathered in the pre-pass; check its statement.
                self.check_stmt(body, ret)
            }
            StmtKind::Return(Some(expr)) => {
                self.check_expr(expr)?;
                // the value converts to the return type as if by assignment
                // (6.8.6.4p3), so the same constraint applies
                check_assign(ret, expr)
            }
            StmtKind::Return(None) => {
                // Every modelled function returns `int`, so a bare `return;` has
                // no value to hand back — diagnose rather than miscompile.
                if *ret == CType::Void {
                    Ok(())
                } else {
                    Err(stmt.span.clone().into_error(anyhow!(
                        "`return;` with no value in a function returning `{ret}`"
                    )))
                }
            }
            StmtKind::Empty => Ok(()),
        }
    }

    /// Compute and store an expression's type. Everything in this subset is
    /// `int`; the walk exists so the slot/annotation design is in place (FE-21).
    fn check_expr(&self, expr: &mut Expr) -> Result<()> {
        let span = expr.span.clone();
        let ty = match &mut expr.kind {
            ExprKind::IntLit { ty, .. } => ty.clone(),
            // an identifier's type is its declaration's
            ExprKind::Ident { name } => match self.lookup(name) {
                Some(ty) => ty.clone(),
                None if self.info.funcs.contains_key(name.as_str()) => {
                    return Err(span
                        .into_error(anyhow!("function designators are not yet supported (TBD)")));
                }
                None => {
                    return Err(span.into_error(anyhow!("use of undeclared identifier `{name}`")));
                }
            },
            ExprKind::Cond { cond, then, els } => {
                self.check_expr(cond)?;
                self.check_expr(then)?;
                self.check_expr(els)?;
                let (t, v) = (
                    then.ty.as_ref().expect("just annotated"),
                    els.ty.as_ref().expect("just annotated"),
                );
                // Pointer arms take the one pointer type, with a null pointer
                // constant absorbed into it; arithmetic arms balance under the
                // usual arithmetic conversions (6.5.15p5).
                if t.is_pointer() || v.is_pointer() {
                    if t == v || (t.is_pointer() && is_npc(els)) {
                        t.clone()
                    } else if v.is_pointer() && is_npc(then) {
                        v.clone()
                    } else {
                        return Err(span.into_error(anyhow!(
                            "type mismatch in conditional expression (`{t}` vs `{v}`)"
                        )));
                    }
                } else {
                    CType::usual_arith(t, v)
                }
            }
            ExprKind::Call { callee, args } => {
                // A name in scope is an object, not a function — it can't be
                // called (function pointers are a later item).
                if self.lookup(callee).is_some() {
                    return Err(
                        span.into_error(anyhow!("called object `{callee}` is not a function"))
                    );
                }
                let Some(sig) = self.info.funcs.get(callee.as_str()) else {
                    return Err(span.into_error(anyhow!("call to undeclared function `{callee}`")));
                };
                // Arity: exact for a prototyped function; a variadic tail (once
                // it exists) only relaxes the upper bound.
                let (param_tys, varargs, ret) = (sig.params.clone(), sig.varargs, sig.ret.clone());
                if args.len() < param_tys.len() || (!varargs && args.len() > param_tys.len()) {
                    return Err(span.into_error(anyhow!(
                        "`{callee}` takes {} argument(s), but {} given",
                        param_tys.len(),
                        args.len()
                    )));
                }
                for (arg, pty) in args.iter_mut().zip(&param_tys) {
                    self.check_expr(arg)?;
                    // each argument converts to its parameter's type as if by
                    // assignment (6.5.2.2p4), so the same constraint applies
                    check_assign(pty, arg)?;
                }
                ret
            }
            ExprKind::Assign { lhs, rhs } => {
                // the modifiable-lvalue check (6.5.16)
                if !is_lvalue(&lhs.kind) {
                    return Err(span.into_error(anyhow!("left operand of `=` is not assignable")));
                }
                self.check_expr(lhs)?;
                self.check_expr(rhs)?;
                // the assignment's type is the lhs's; the rhs must convert to
                // it as 6.5.16.1p1 permits
                let lt = lhs.ty.clone().expect("just annotated");
                check_assign(&lt, rhs)?;
                lt
            }
            ExprKind::CompoundAssign { op, lhs, rhs } => {
                // The same modifiable-lvalue rule as `=` (6.5.16.2). A pointer
                // lhs is valid only under `+=`/`-=` with an integer rhs
                // (stepping by element); a pointer rhs never converts into an
                // arithmetic lhs.
                if !is_lvalue(&lhs.kind) {
                    return Err(span.into_error(anyhow!(
                        "left operand of compound assignment is not assignable"
                    )));
                }
                self.check_expr(lhs)?;
                self.check_expr(rhs)?;
                let (l, r) = (
                    lhs.ty.as_ref().expect("just annotated"),
                    rhs.ty.as_ref().expect("just annotated"),
                );
                let ok = if l.is_pointer() {
                    matches!(op, BinOp::Add | BinOp::Sub) && r.is_integer()
                } else {
                    !r.is_pointer()
                };
                if !ok {
                    return Err(
                        span.into_error(anyhow!("invalid operands to `{op}=` (`{l}` and `{r}`)"))
                    );
                }
                l.clone()
            }
            ExprKind::IncDec { expr: inner, .. } => {
                // `++`/`--` need a modifiable lvalue (6.5.2.4/6.5.3.1); a
                // pointer operand steps by one element (6.5.6). The result is
                // the operand's type, whether prefix (new value) or postfix
                // (old).
                if !is_lvalue(&inner.kind) {
                    return Err(
                        span.into_error(anyhow!("operand of `++`/`--` is not a modifiable lvalue"))
                    );
                }
                self.check_expr(inner)?;
                inner.ty.clone().expect("just annotated")
            }
            ExprKind::Comma { lhs, rhs } => {
                // `lhs` is evaluated and discarded; the result is `rhs` (6.5.17).
                self.check_expr(lhs)?;
                self.check_expr(rhs)?;
                rhs.ty.clone().expect("just annotated")
            }
            ExprKind::Unary { op, expr: inner } => {
                self.check_expr(inner)?;
                match op {
                    // `-x`/`~x` need an arithmetic operand and yield its
                    // promoted type (6.5.3.3); `!` accepts any scalar (a
                    // pointer tests against null) and yields a 0/1 `int`
                    UnOp::Neg | UnOp::BitNot => {
                        let t = inner.ty.as_ref().expect("just annotated");
                        if !t.is_integer() {
                            return Err(span.into_error(anyhow!(
                                "wrong type argument (`{t}`) to unary `-`/`~`"
                            )));
                        }
                        t.promote()
                    }
                    UnOp::Not => CType::INT,
                }
            }
            ExprKind::AddrOf { expr: inner } => {
                // `&` needs an lvalue (6.5.3.2p1). `&*p` is fine — the `&`/`*`
                // pair cancels without an access (p4).
                if !is_lvalue(&inner.kind) {
                    return Err(span.into_error(anyhow!("lvalue required as unary `&` operand")));
                }
                self.check_expr(inner)?;
                CType::Ptr(Box::new(inner.ty.clone().expect("just annotated")))
            }
            ExprKind::Deref { expr: inner } => {
                self.check_expr(inner)?;
                match inner.ty.as_ref().expect("just annotated") {
                    CType::Ptr(pointee) => (**pointee).clone(),
                    other => {
                        return Err(span.into_error(anyhow!(
                            "invalid type argument of unary `*` (have `{other}`)"
                        )));
                    }
                }
            }
            ExprKind::Cast { ty, expr: inner } => {
                self.check_expr(inner)?;
                // 6.5.4 allows `void` or scalar targets. Casts *to* a pointer
                // type stay TBD: a type-punned pointer would break the
                // 8-byte-slot access model (see hir/build). A pointer *source*
                // converting to an integer is exact and fine.
                if ty.is_pointer() {
                    return Err(span.into_error(anyhow!(
                        "casts to pointer types are not yet supported (TBD)"
                    )));
                }
                if !supported_scalar(ty) {
                    return Err(
                        span.into_error(anyhow!("cast to `{ty}` is not yet supported (TBD)"))
                    );
                }
                ty.clone()
            }
            ExprKind::Binary { op, lhs, rhs } => {
                self.check_expr(lhs)?;
                self.check_expr(rhs)?;
                let (l, r) = (
                    lhs.ty.as_ref().expect("just annotated"),
                    rhs.ty.as_ref().expect("just annotated"),
                );
                // Pointer operands: same-typed comparisons (equality also
                // against a null pointer constant, 6.5.9p2), the truth-testing
                // `&&`/`||`, and the additive operators (6.5.6) — pointer
                // plus/minus integer yields the pointer's type, and the
                // difference of two same-typed pointers is `ptrdiff_t`
                // (`long` on this target). Everything else is invalid.
                if l.is_pointer() || r.is_pointer() {
                    let rty = match op {
                        BinOp::LogAnd | BinOp::LogOr => CType::INT,
                        BinOp::Eq | BinOp::Ne if l == r || is_npc(lhs) || is_npc(rhs) => CType::INT,
                        BinOp::Lt | BinOp::Gt | BinOp::Le | BinOp::Ge if l == r => CType::INT,
                        BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Gt | BinOp::Le | BinOp::Ge => {
                            return Err(span.into_error(anyhow!(
                                "comparison of incompatible types `{l}` and `{r}`"
                            )));
                        }
                        BinOp::Add if l.is_pointer() && r.is_integer() => l.clone(),
                        BinOp::Add if l.is_integer() && r.is_pointer() => r.clone(),
                        BinOp::Sub if l.is_pointer() && r.is_integer() => l.clone(),
                        BinOp::Sub if l.is_pointer() && l == r => CType::LONG,
                        _ => {
                            return Err(span.into_error(anyhow!(
                                "invalid operands to binary `{op}` (`{l}` and `{r}`)"
                            )));
                        }
                    };
                    expr.ty = Some(rty);
                    return Ok(());
                }
                match op {
                    // arithmetic and bitwise operators: the usual arithmetic
                    // conversions produce the common (result) type (6.3.1.8)
                    BinOp::Add
                    | BinOp::Sub
                    | BinOp::Mul
                    | BinOp::Div
                    | BinOp::Rem
                    | BinOp::BitAnd
                    | BinOp::BitOr
                    | BinOp::BitXor => CType::usual_arith(l, r),
                    // shifts take each operand's *own* promotion; the result is
                    // the promoted left operand (6.5.7p3) — no UAC balancing
                    BinOp::Shl | BinOp::Shr => l.promote(),
                    // relational / equality operators yield a 0/1 `int`
                    BinOp::Lt | BinOp::Gt | BinOp::Le | BinOp::Ge | BinOp::Eq | BinOp::Ne => {
                        CType::INT
                    }
                    // short-circuit operators also yield a 0/1 `int` (6.5.13/14)
                    BinOp::LogAnd | BinOp::LogOr => CType::INT,
                }
            }
        };
        expr.ty = Some(ty);
        Ok(())
    }
}

/// Is this type in the currently-modelled subset? The full integer family
/// (`bool`..`long`, both signednesses) and pointers into it, at any depth;
/// floats and `void *` are the next widenings.
fn supported_scalar(ty: &CType) -> bool {
    match ty {
        CType::Ptr(inner) => supported_scalar(inner),
        _ => ty.is_integer(),
    }
}

/// The lvalues of the current subset (6.5.1): a named object or a
/// dereference. Parenthesised forms already collapsed in the parser.
fn is_lvalue(kind: &ExprKind) -> bool {
    matches!(kind, ExprKind::Ident { .. } | ExprKind::Deref { .. })
}

/// A null pointer constant (6.3.2.3p3): an integer constant expression with
/// value 0. (The `(void *)0` spelling waits on `void *` itself.)
fn is_npc(e: &Expr) -> bool {
    e.ty.as_ref().is_some_and(CType::is_integer) && matches!(const_eval_int(e), Ok(Some(0)))
}

/// The simple-assignment constraint (6.5.16.1p1) for the pointer-involving
/// cases; arithmetic-to-arithmetic is always implicitly convertible and
/// passes through. Applied wherever conversion-as-if-by-assignment happens:
/// `=`, initializers, `return`, and call arguments. Erroring (not warning)
/// on the mismatches matches GCC 14+, where C23 hardened these.
fn check_assign(dst: &CType, src: &Expr) -> Result<()> {
    let sty = src.ty.as_ref().expect("operand checked before conversion");
    let ok = match (dst, sty) {
        (CType::Ptr(_), CType::Ptr(_)) => dst == sty,
        // a null pointer constant converts to any pointer type (6.3.2.3p3)
        (CType::Ptr(_), _) => is_npc(src),
        // a pointer assigns to `bool` (the `!= 0` test) but no other integer
        (CType::Bool, CType::Ptr(_)) => true,
        (_, CType::Ptr(_)) => false,
        _ => true,
    };
    if ok {
        Ok(())
    } else {
        Err(src
            .span
            .clone()
            .into_error(anyhow!("incompatible types assigning `{sty}` to `{dst}`")))
    }
}

/// Fold an integer constant expression (6.6p6) to its value, or `Ok(None)` if
/// `e` is not one. The seed of the HIR const-eval pass (HIR-CONST-1).
///
/// Folding types every subexpression as sema would (promotions, the usual
/// arithmetic conversions, casts), so an `unsigned` operand compares, divides,
/// and shifts unsigned and wraps at its own width. The value is canonical: the
/// 64-bit extension of its type's bits, as `convert_const` produces. An
/// evaluation with undefined behavior (signed overflow, division by zero, an
/// out-of-range shift) breaks 6.6p4 and is an error, unless it sits in an
/// operand that is never evaluated (6.6p3): the untaken `?:` arm, or a
/// short-circuited `&&`/`||` operand.
pub(crate) fn const_eval_int(e: &Expr) -> Result<Option<i64>> {
    match fold(e, true) {
        Ok((v, _)) => Ok(Some(v)),
        Err(NoConst::NotIce) => Ok(None),
        Err(NoConst::Ub(err)) => Err(err),
    }
}

/// Convert a canonical constant to the integer type `ty` (6.3.1.2/6.3.1.3):
/// `bool` tests against zero; every other type keeps its low bits and
/// re-extends them, which is modular for unsigned targets and, as in GCC, for
/// signed ones.
pub(crate) fn convert_const(v: i64, ty: &CType) -> i64 {
    match (ty, ty.size()) {
        (CType::Bool, _) => (v != 0) as i64,
        (_, 1) if ty.is_signed() => v as i8 as i64,
        (_, 1) => v as u8 as i64,
        (_, 2) if ty.is_signed() => v as i16 as i64,
        (_, 2) => v as u16 as i64,
        (_, 4) if ty.is_signed() => v as i32 as i64,
        (_, 4) => v as u32 as i64,
        _ => v,
    }
}

// Why a subexpression folds to no value: it is not an integer constant
// expression, or evaluating it has undefined behavior (already diagnosed).
enum NoConst {
    NotIce,
    Ub(Error),
}

/// Fold `e` to its canonical value and type. `live` is false inside an
/// operand that is never evaluated: it must still be an integer constant
/// expression, and its type still counts (a `?:` result balances both arms),
/// but undefined behavior in it is not an error and its value is unused.
fn fold(e: &Expr, live: bool) -> std::result::Result<(i64, CType), NoConst> {
    // An operation with undefined behavior: an error when evaluated, a
    // placeholder value of the right type when not.
    let ub = |msg: String, ty: CType| {
        if live {
            Err(NoConst::Ub(e.span.clone().into_error(anyhow!("{msg}"))))
        } else {
            Ok((0, ty))
        }
    };
    // A signed result computed exactly, or overflow if `ty` can't hold it.
    let exact = |r: i128, ty: CType| {
        if convert_const(r as i64, &ty) as i128 == r {
            Ok((r as i64, ty))
        } else {
            let msg = format!("integer overflow in constant expression of type `{ty}`");
            ub(msg, ty)
        }
    };
    match &e.kind {
        ExprKind::IntLit { value, ty } => Ok((convert_const(*value as i64, ty), ty.clone())),
        // a cast to an integer type is permitted (6.6p6); the operand is
        // already an integer here, since every leaf is one
        ExprKind::Cast { ty, expr } if ty.is_integer() => {
            let (v, _) = fold(expr, live)?;
            Ok((convert_const(v, ty), ty.clone()))
        }
        ExprKind::Unary { op, expr } => {
            let (v, vt) = fold(expr, live)?;
            let t = vt.promote();
            let v = convert_const(v, &t);
            match op {
                UnOp::Neg if t.is_signed() => exact(-(v as i128), t),
                UnOp::Neg => Ok((convert_const(v.wrapping_neg(), &t), t)),
                UnOp::BitNot => Ok((convert_const(!v, &t), t)),
                UnOp::Not => Ok(((v == 0) as i64, CType::INT)),
            }
        }
        ExprKind::Binary { op: op @ (BinOp::LogAnd | BinOp::LogOr), lhs, rhs } => {
            // the right operand is evaluated only if the left doesn't decide
            let (a, _) = fold(lhs, live)?;
            let decided = (a != 0) == (*op == BinOp::LogOr);
            let (b, _) = fold(rhs, live && !decided)?;
            let r = if decided { a != 0 } else { b != 0 };
            Ok((r as i64, CType::INT))
        }
        ExprKind::Binary { op: op @ (BinOp::Shl | BinOp::Shr), lhs, rhs } => {
            // each operand is promoted on its own; the result has the
            // promoted left type (6.5.7p3), and a count outside its width is
            // undefined
            let (a, at) = fold(lhs, live)?;
            let (n, nt) = fold(rhs, live)?;
            let t = at.promote();
            let a = convert_const(a, &t);
            let bits = 8 * t.size() as u64;
            if (nt.is_signed() && n < 0) || n as u64 >= bits {
                return ub(format!("shift count `{n}` is out of range for `{t}`"), t);
            }
            match op {
                BinOp::Shl if !t.is_signed() => Ok((convert_const(a << n, &t), t)),
                BinOp::Shl if a < 0 => ub(format!("left shift of negative value `{a}`"), t),
                BinOp::Shl => exact((a as i128) << n, t),
                _ if t.is_signed() => Ok((a >> n, t)),
                _ => Ok((((a as u64) >> n) as i64, t)),
            }
        }
        ExprKind::Binary { op, lhs, rhs } => {
            // both operands convert to their common type (6.3.1.8), which is
            // also the result type of the arithmetic and bitwise operators
            let (a, at) = fold(lhs, live)?;
            let (b, bt) = fold(rhs, live)?;
            let t = CType::usual_arith(&at, &bt);
            let (a, b) = (convert_const(a, &t), convert_const(b, &t));
            let signed = t.is_signed();
            let cmp = |r: bool| Ok((r as i64, CType::INT));
            match op {
                BinOp::Lt if signed => cmp(a < b),
                BinOp::Gt if signed => cmp(a > b),
                BinOp::Le if signed => cmp(a <= b),
                BinOp::Ge if signed => cmp(a >= b),
                BinOp::Lt => cmp((a as u64) < (b as u64)),
                BinOp::Gt => cmp((a as u64) > (b as u64)),
                BinOp::Le => cmp((a as u64) <= (b as u64)),
                BinOp::Ge => cmp((a as u64) >= (b as u64)),
                BinOp::Eq => cmp(a == b),
                BinOp::Ne => cmp(a != b),
                BinOp::Div | BinOp::Rem if b == 0 => ub("division by zero".into(), t),
                // `a % b` is undefined exactly when `a / b` overflows (6.5.5p6)
                BinOp::Div | BinOp::Rem if signed => {
                    let (a, b) = (a as i128, b as i128);
                    let (_, t) = exact(a / b, t)?;
                    let r = if *op == BinOp::Div { a / b } else { a % b };
                    Ok((r as i64, t))
                }
                BinOp::Add if signed => exact(a as i128 + b as i128, t),
                BinOp::Sub if signed => exact(a as i128 - b as i128, t),
                BinOp::Mul if signed => exact(a as i128 * b as i128, t),
                _ => {
                    let (a, b) = (a as u64, b as u64);
                    let r = match op {
                        BinOp::Add => a.wrapping_add(b),
                        BinOp::Sub => a.wrapping_sub(b),
                        BinOp::Mul => a.wrapping_mul(b),
                        BinOp::Div => a / b,
                        BinOp::Rem => a % b,
                        BinOp::BitAnd => a & b,
                        BinOp::BitOr => a | b,
                        BinOp::BitXor => a ^ b,
                        _ => unreachable!("`{op}` is handled above"),
                    };
                    Ok((convert_const(r as i64, &t), t))
                }
            }
        }
        // only the taken arm is evaluated, but the result type balances both
        // (6.5.15p5)
        ExprKind::Cond { cond, then, els } => {
            let (c, _) = fold(cond, live)?;
            let (tv, tt) = fold(then, live && c != 0)?;
            let (ev, et) = fold(els, live && c == 0)?;
            let t = CType::usual_arith(&tt, &et);
            Ok((convert_const(if c != 0 { tv } else { ev }, &t), t))
        }
        // a comma operator may appear only where it is never evaluated (6.6p3)
        ExprKind::Comma { lhs, rhs } if !live => {
            fold(lhs, false)?;
            fold(rhs, false)
        }
        _ => Err(NoConst::NotIce),
    }
}
