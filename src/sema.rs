use std::collections::{HashMap, HashSet};

use anyhow::anyhow;

use crate::ast::{
    ArrayDim, BinOp, CType, Derived, Expr, ExprKind, ExtDecl, ExtDeclKind, Param, Stmt, StmtKind,
    TranslationUnit, UnOp,
};
use crate::diagnostic::{Error, Span};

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
        for decl in &mut unit.decls {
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

    fn collect(&mut self, decl: &mut ExtDecl) -> Result<()> {
        let (ret, ret_derived, ident, params, varargs, defined) = match &mut decl.kind {
            ExtDeclKind::FuncDef { ret, ret_derived, ident, params, varargs, .. } => {
                (ret, ret_derived, ident, params, *varargs, true)
            }
            ExtDeclKind::FuncDecl { ret, ret_derived, ident, params, varargs } => {
                (ret, ret_derived, ident, params, *varargs, false)
            }
        };

        self.complete_type(ret, ret_derived, false)?;
        // a function returns neither an array nor a function (6.7.6.3p1)
        if let CType::Array(..) = ret {
            return Err(decl.span.clone().into_error(anyhow!(
                "`{ident}` declared as a function returning an array"
            )));
        }
        // Current subset: `void`, the integer family, and pointers. Floats
        // are the next widening (TBD).
        if *ret != CType::Void && !supported_scalar(ret) {
            return Err(decl
                .span
                .clone()
                .into_error(anyhow!("`{ret}` functions are not yet supported (TBD)")));
        }
        // A parameter's array sizes may name the parameters before it (its
        // scope begins after its declarator, 6.2.1p7), so they are entered
        // into a prototype scope as they complete.
        self.scopes.push(HashMap::new());
        for p in params.iter_mut() {
            self.complete_type(&mut p.ty, &mut p.derived, true)?;
            if let Some(name) = &p.name {
                let scope = self.scopes.last_mut().unwrap();
                scope.insert(name.clone(), p.ty.clone());
            }
            // an unnamed lone `void` is the empty list, parsed as no params;
            // any other `void` parameter has an incomplete type (6.7.6.3p4)
            if p.ty == CType::Void {
                return Err(p
                    .span
                    .clone()
                    .into_error(anyhow!("parameter has `void` type")));
            }
            if !supported_scalar(&p.ty) {
                return Err(p
                    .span
                    .clone()
                    .into_error(anyhow!("`{}` parameters are not yet supported (TBD)", p.ty)));
            }
        }
        self.scopes.pop();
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

    /// Complete a declared type (6.7.6): apply `derived` to the base type
    /// `ty`, innermost derivation first, leaving the declared type in `ty`
    /// and emptying `derived`. Each array size must be a positive integer
    /// constant expression — a runtime size would make a VLA (TBD). In a
    /// parameter (`param`), an outermost array adjusts to a pointer to its
    /// element (6.7.6.3p7), so its size, if any, is checked but unused, and
    /// may be omitted.
    fn complete_type(&self, ty: &mut CType, derived: &mut Vec<Derived>, param: bool) -> Result<()> {
        // which derivations are arrays, to tell an omitted size apart from
        // an array of incomplete arrays
        let arrays: Vec<bool> = derived
            .iter()
            .map(|d| matches!(d, Derived::Array(_)))
            .collect();
        for (i, d) in derived.iter_mut().enumerate().rev() {
            let adjust = param && i == 0;
            let dim = match d {
                Derived::Ptr => {
                    *ty = CType::Ptr(Box::new(ty.clone()));
                    continue;
                }
                // a function type anywhere but outermost in a function's own
                // declarator: a function pointer, or a parameter adjusted to
                // one (6.7.6.3p8)
                Derived::Func { span, .. } => {
                    return Err(span
                        .clone()
                        .into_error(anyhow!("function pointers are not yet supported (TBD)")));
                }
                Derived::Array(dim) => dim,
            };
            // an element type must be complete (p1), even where the
            // parameter adjustment would discard the array
            if *ty == CType::Void {
                return Err(dim
                    .span
                    .clone()
                    .into_error(anyhow!("declaration of an array of `void`")));
            }
            // likewise a `[]` array as the element of another array
            if dim.size.is_none() && i > 0 && arrays[i - 1] {
                return Err(dim
                    .span
                    .clone()
                    .into_error(anyhow!("array type has incomplete element type")));
            }
            let n = self.array_size(dim, adjust)?;
            if adjust {
                *ty = CType::Ptr(Box::new(ty.clone()));
                continue;
            }
            // an object's size must fit `ptrdiff_t` (`size_t` arithmetic on
            // it would otherwise wrap)
            let fits = usize::try_from(n)
                .ok()
                .and_then(|n| ty.size().checked_mul(n))
                .is_some_and(|s| s <= isize::MAX as usize);
            if !fits {
                return Err(dim
                    .span
                    .clone()
                    .into_error(anyhow!("size of array is too large")));
            }
            *ty = CType::Array(Box::new(ty.clone()), n as usize);
        }
        derived.clear();
        Ok(())
    }

    /// Check and fold one array suffix's size. Only a suffix the parameter
    /// adjustment discards (`unused`) may omit it — elsewhere a `[]` is an
    /// incomplete array type, which needs an initializer or a later
    /// declaration to complete it (TBD).
    fn array_size(&self, dim: &mut ArrayDim, unused: bool) -> Result<u64> {
        let Some(size) = &mut dim.size else {
            if unused {
                return Ok(0);
            }
            return Err(dim.span.clone().into_error(anyhow!(
                "arrays of unknown size are not yet supported (TBD)"
            )));
        };
        self.check_expr(size)?;
        let err = |msg: &str| size.span.clone().into_error(anyhow!("{msg}"));
        let sty = size.ty.clone().expect("just annotated");
        if !sty.is_integer() {
            return Err(err(&format!("size of array has non-integer type `{sty}`")));
        }
        match const_eval_int(size)? {
            Some(n) if sty.is_signed() && n < 0 => Err(err("size of array is negative")),
            Some(0) => Err(err("zero-length arrays are not yet supported (TBD)")),
            // canonical, so an unsigned size reads back as `u64`
            Some(n) => Ok(n as u64),
            None => Err(err("array size is not an integer constant expression \
                 (variable-length arrays are TBD)")),
        }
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
            StmtKind::Decl { ty, derived, name, init } => {
                // `T a[]` is an incomplete type; only an initializer could
                // complete it (6.7.10p22) — without one there's no object
                if let (Some(Derived::Array(ArrayDim { size: None, span })), None) =
                    (derived.first(), &init)
                {
                    return Err(span
                        .clone()
                        .into_error(anyhow!("array size missing in `{name}`")));
                }
                // The declarator completes before the name enters scope
                // (6.2.1p7), so its array sizes can't refer to it.
                self.complete_type(ty, derived, false)?;
                // an object needs a complete type (6.7p7); `void` never is
                if *ty == CType::Void {
                    return Err(stmt
                        .span
                        .clone()
                        .into_error(anyhow!("variable `{name}` declared `void`")));
                }
                // Current subset: the integer family, pointers, and arrays.
                if !supported_object(ty) {
                    return Err(stmt
                        .span
                        .clone()
                        .into_error(anyhow!("`{ty}` locals are not yet supported (TBD)")));
                }
                if matches!(ty, CType::Array(..)) && init.is_some() {
                    return Err(stmt
                        .span
                        .clone()
                        .into_error(anyhow!("array initializers are not yet supported (TBD)")));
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
                    convert(init, ty);
                }
                Ok(())
            }
            StmtKind::Expr(expr) => self.check_maybe_void(expr),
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
                    self.check_maybe_void(step)?;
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
                // it undergoes the integer promotions (6.8.4.2p5)
                let ty = ty.promote();
                convert(disc, &ty);
                self.switches
                    .push(SwitchAcc { ty, values: HashSet::new(), has_default: false });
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
                // The label converts to the promoted controlling type, the
                // type it dispatches in (6.8.4.2p5), and must be an integer
                // constant expression (p3).
                self.check_expr(value)?;
                let acc = self.switches.last_mut().unwrap();
                convert(value, &acc.ty);
                let Some(v) = const_eval_int(value)? else {
                    return Err(value
                        .span
                        .clone()
                        .into_error(anyhow!("case label is not an integer constant expression")));
                };
                // labels are distinct after that conversion (p3)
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
            StmtKind::Return(Some(expr)) if *ret == CType::Void => {
                // ISO C forbids it outright (6.8.6.4p1); GNU C accepts a
                // `void` operand
                self.check_maybe_void(expr)?;
                let msg = if expr.ty == Some(CType::Void) {
                    "`return` of a `void` expression is not yet supported (TBD)"
                } else {
                    "`return` with a value in a function returning `void`"
                };
                Err(expr.span.clone().into_error(anyhow!("{msg}")))
            }
            StmtKind::Return(Some(expr)) => {
                self.check_expr(expr)?;
                // the value converts to the return type as if by assignment
                // (6.8.6.4p3), so the same constraint applies
                check_assign(ret, expr)?;
                convert(expr, ret);
                Ok(())
            }
            StmtKind::Return(None) => {
                // A bare `return;` has no value for a non-`void` function to
                // hand back — an error since C99 (6.8.6.4p1).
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

    /// Check an expression whose value is used — every context except the
    /// few `check_object` and `check_maybe_void` serve. A `void` expression
    /// has no value to use (6.3.2.2).
    fn check_expr(&self, expr: &mut Expr) -> Result<()> {
        self.check_maybe_void(expr)?;
        if expr.ty == Some(CType::Void) {
            return Err(expr
                .span
                .clone()
                .into_error(anyhow!("void value not ignored as it ought to be")));
        }
        Ok(())
    }

    /// Check an expression that may be `void` (6.3.2.2): one evaluated only
    /// for its side effects — an expression statement, a `for` step, either
    /// comma operand, a cast-to-`void` operand — or a `?:` arm, which can be
    /// `void` if the other is. An array result decays to a pointer to its
    /// first element (6.3.2.1p3), as an explicit `Convert`.
    fn check_maybe_void(&self, expr: &mut Expr) -> Result<()> {
        self.check_object(expr)?;
        if let Some(ty @ CType::Array(..)) = &expr.ty {
            let ptr = ty.decay();
            convert(expr, &ptr);
        }
        Ok(())
    }

    /// Compute and store an expression's type, and make each implicit
    /// conversion of its operands an explicit `Convert` node (design.org:
    /// everything implicit is explicit before HIR), so later stages read the
    /// conversions off the tree instead of re-deriving them. An array result
    /// keeps its type: this entry point is for the operand of `&` and the
    /// target of an assignment, which designate the array object itself.
    fn check_object(&self, expr: &mut Expr) -> Result<()> {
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
                self.check_maybe_void(then)?;
                self.check_maybe_void(els)?;
                let (t, v) = (
                    then.ty.as_ref().expect("just annotated"),
                    els.ty.as_ref().expect("just annotated"),
                );
                // Two `void` arms make a `void` result (6.5.15p5). Pointer
                // arms take the one pointer type, with a null pointer
                // constant absorbed into it, or else `void *` if either arm
                // is one (p6); arithmetic arms balance under the usual
                // arithmetic conversions (p5). Both arms convert to the
                // result.
                let ty = if *t == CType::Void || *v == CType::Void {
                    if t != v {
                        return Err(span.into_error(anyhow!(
                            "type mismatch in conditional expression (`{t}` vs `{v}`)"
                        )));
                    }
                    CType::Void
                } else if t.is_pointer() || v.is_pointer() {
                    if t == v || (t.is_pointer() && is_npc(els)) {
                        t.clone()
                    } else if v.is_pointer() && is_npc(then) {
                        v.clone()
                    } else if t.is_pointer() && v.is_pointer() && (is_void_ptr(t) || is_void_ptr(v))
                    {
                        CType::Ptr(Box::new(CType::Void))
                    } else {
                        return Err(span.into_error(anyhow!(
                            "type mismatch in conditional expression (`{t}` vs `{v}`)"
                        )));
                    }
                } else {
                    CType::usual_arith(t, v)
                };
                convert(then, &ty);
                convert(els, &ty);
                ty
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
                    convert(arg, pty);
                }
                ret
            }
            ExprKind::Assign { lhs, rhs } => {
                // the modifiable-lvalue check (6.5.16)
                if !is_lvalue(&lhs.kind) {
                    return Err(span.into_error(anyhow!("left operand of `=` is not assignable")));
                }
                self.check_object(lhs)?;
                self.check_expr(rhs)?;
                check_modifiable(lhs)?;
                // the assignment's type is the lhs's; the rhs must convert to
                // it as 6.5.16.1p1 permits
                let lt = lhs.ty.clone().expect("just annotated");
                check_assign(&lt, rhs)?;
                convert(rhs, &lt);
                lt
            }
            ExprKind::CompoundAssign { op, lhs, rhs, comp_ty } => {
                // The same modifiable-lvalue rule as `=` (6.5.16.2). A pointer
                // lhs is valid only under `+=`/`-=` with an integer rhs
                // (stepping by element); a pointer rhs never converts into an
                // arithmetic lhs.
                if !is_lvalue(&lhs.kind) {
                    return Err(span.into_error(anyhow!(
                        "left operand of compound assignment is not assignable"
                    )));
                }
                self.check_object(lhs)?;
                self.check_expr(rhs)?;
                check_modifiable(lhs)?;
                let (l, r) = (
                    lhs.ty.clone().expect("just annotated"),
                    rhs.ty.clone().expect("just annotated"),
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
                check_steppable(&l, &span)?;
                // `lhs op= rhs` computes as `lhs op rhs` would, so its operands
                // convert as that operator's do (see `Binary`); a pointer
                // steps by an unconverted index
                *comp_ty = Some(if l.is_pointer() {
                    l.clone()
                } else if matches!(op, BinOp::Shl | BinOp::Shr) {
                    convert(rhs, &r.promote());
                    l.promote()
                } else {
                    let common = CType::usual_arith(&l, &r);
                    convert(rhs, &common);
                    common
                });
                l
            }
            ExprKind::IncDec { expr: inner, comp_ty, .. } => {
                // `++`/`--` need a modifiable lvalue (6.5.2.4/6.5.3.1); a
                // pointer operand steps by one element (6.5.6). The result is
                // the operand's type, whether prefix (new value) or postfix
                // (old); an integer computes `x + 1` in the common type of
                // its type and `int`.
                if !is_lvalue(&inner.kind) {
                    return Err(
                        span.into_error(anyhow!("operand of `++`/`--` is not a modifiable lvalue"))
                    );
                }
                self.check_object(inner)?;
                check_modifiable(inner)?;
                let ty = inner.ty.clone().expect("just annotated");
                check_steppable(&ty, &span)?;
                *comp_ty = Some(if ty.is_pointer() {
                    ty.clone()
                } else {
                    CType::usual_arith(&ty, &CType::INT)
                });
                ty
            }
            ExprKind::Comma { lhs, rhs } => {
                // `lhs` is evaluated and discarded; the result is `rhs`
                // (6.5.17), which may be `void` itself
                self.check_maybe_void(lhs)?;
                self.check_maybe_void(rhs)?;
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
                        let t = t.promote();
                        convert(inner, &t);
                        t
                    }
                    UnOp::Not => CType::INT,
                }
            }
            ExprKind::AddrOf { expr: inner } => {
                // `&` needs an lvalue (6.5.3.2p1). `&*p` is fine — the `&`/`*`
                // pair cancels without an access (p4). An array operand does
                // not decay: `&a` points to the whole array.
                if !is_lvalue(&inner.kind) {
                    return Err(span.into_error(anyhow!("lvalue required as unary `&` operand")));
                }
                self.check_object(inner)?;
                CType::Ptr(Box::new(inner.ty.clone().expect("just annotated")))
            }
            ExprKind::Deref { expr: inner } => {
                // `*a` on an array is `*&a[0]`: the operand has decayed
                self.check_expr(inner)?;
                match inner.ty.as_ref().expect("just annotated") {
                    // `*v` of a `void *` is a `void` expression (6.5.3.2p4),
                    // good only to be discarded or have its address taken
                    CType::Ptr(pointee) => (**pointee).clone(),
                    other => {
                        return Err(span.into_error(anyhow!(
                            "invalid type argument of unary `*` (have `{other}`)"
                        )));
                    }
                }
            }
            ExprKind::Cast { ty, derived, expr: inner } => {
                if let Some(Derived::Func { .. }) = derived.first() {
                    return Err(span.into_error(anyhow!("cast specifies function type")));
                }
                self.complete_type(ty, derived, false)?;
                // a cast to `void` discards its operand's value, if any
                // (6.3.2.2)
                if *ty == CType::Void {
                    self.check_maybe_void(inner)?;
                    expr.ty = Some(CType::Void);
                    return Ok(());
                }
                self.check_expr(inner)?;
                // 6.5.4 allows `void` or scalar targets from a scalar operand
                // (every operand is, after decay). Between integers and
                // pointers, in either direction or pointer to pointer, the
                // canonical 64-bit form already is the converted value
                // (6.3.2.3p5/p6, as GCC maps them); a narrower integer
                // target keeps the pointer's low bits.
                if let CType::Array(..) = ty {
                    return Err(span.into_error(anyhow!("cast specifies array type `{ty}`")));
                }
                if !supported_scalar(ty) {
                    return Err(
                        span.into_error(anyhow!("cast to `{ty}` is not yet supported (TBD)"))
                    );
                }
                ty.clone()
            }
            ExprKind::Convert { .. } => {
                unreachable!("sema inserts conversions only into checked expressions")
            }
            ExprKind::Binary { op, lhs, rhs } => {
                self.check_expr(lhs)?;
                self.check_expr(rhs)?;
                let (l, r) = (
                    lhs.ty.clone().expect("just annotated"),
                    rhs.ty.clone().expect("just annotated"),
                );
                // Pointer operands: same-typed comparisons (equality also
                // against a null pointer constant or a `void *`, 6.5.9p2, the
                // other operand converting to that type, p5), the
                // truth-testing `&&`/`||`, and the additive operators (6.5.6)
                // — pointer plus/minus integer yields the pointer's type, and
                // the difference of two same-typed pointers is `ptrdiff_t`
                // (`long` on this target). Everything else is invalid. The
                // index of `p ± n` is not converted: it scales by the element
                // size as it is.
                if l.is_pointer() || r.is_pointer() {
                    let ptr = if l.is_pointer() { l.clone() } else { r.clone() };
                    let rty = match op {
                        BinOp::LogAnd | BinOp::LogOr => CType::INT,
                        BinOp::Eq | BinOp::Ne if l == r => CType::INT,
                        BinOp::Eq | BinOp::Ne if r.is_pointer() && is_npc(lhs) => {
                            convert(lhs, &r);
                            CType::INT
                        }
                        BinOp::Eq | BinOp::Ne if l.is_pointer() && is_npc(rhs) => {
                            convert(rhs, &l);
                            CType::INT
                        }
                        BinOp::Eq | BinOp::Ne if is_void_ptr(&l) && r.is_pointer() => {
                            convert(rhs, &l);
                            CType::INT
                        }
                        BinOp::Eq | BinOp::Ne if l.is_pointer() && is_void_ptr(&r) => {
                            convert(lhs, &r);
                            CType::INT
                        }
                        BinOp::Lt | BinOp::Gt | BinOp::Le | BinOp::Ge if l == r => CType::INT,
                        BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Gt | BinOp::Le | BinOp::Ge => {
                            return Err(span.into_error(anyhow!(
                                "comparison of incompatible types `{l}` and `{r}`"
                            )));
                        }
                        BinOp::Add if l.is_pointer() && r.is_integer() => l,
                        BinOp::Add if l.is_integer() && r.is_pointer() => r,
                        BinOp::Sub if l.is_pointer() && r.is_integer() => l,
                        BinOp::Sub if l.is_pointer() && l == r => CType::LONG,
                        _ => {
                            return Err(span.into_error(anyhow!(
                                "invalid operands to binary `{op}` (`{l}` and `{r}`)"
                            )));
                        }
                    };
                    if matches!(op, BinOp::Add | BinOp::Sub) {
                        check_steppable(&ptr, &span)?;
                    }
                    expr.ty = Some(rty);
                    return Ok(());
                }
                match op {
                    // arithmetic and bitwise operators: both operands convert
                    // to the usual arithmetic conversions' common type, which
                    // is also the result (6.3.1.8)
                    BinOp::Add
                    | BinOp::Sub
                    | BinOp::Mul
                    | BinOp::Div
                    | BinOp::Rem
                    | BinOp::BitAnd
                    | BinOp::BitOr
                    | BinOp::BitXor => {
                        let common = CType::usual_arith(&l, &r);
                        convert(lhs, &common);
                        convert(rhs, &common);
                        common
                    }
                    // shifts take each operand's *own* promotion; the result is
                    // the promoted left operand (6.5.7p3) — no UAC balancing
                    BinOp::Shl | BinOp::Shr => {
                        convert(lhs, &l.promote());
                        convert(rhs, &r.promote());
                        l.promote()
                    }
                    // relational / equality operators compare in the common
                    // type and yield a 0/1 `int`
                    BinOp::Lt | BinOp::Gt | BinOp::Le | BinOp::Ge | BinOp::Eq | BinOp::Ne => {
                        let common = CType::usual_arith(&l, &r);
                        convert(lhs, &common);
                        convert(rhs, &common);
                        CType::INT
                    }
                    // short-circuit operators test each operand against zero
                    // without converting it, and yield a 0/1 `int` (6.5.13/14)
                    BinOp::LogAnd | BinOp::LogOr => CType::INT,
                }
            }
        };
        expr.ty = Some(ty);
        Ok(())
    }
}

/// Is this scalar type in the currently-modelled subset? The full integer
/// family (`bool`..`long`, both signednesses) and pointers to `void` or to
/// any supported object; floats are the next widening.
fn supported_scalar(ty: &CType) -> bool {
    match ty {
        CType::Ptr(inner) => **inner == CType::Void || supported_object(inner),
        _ => ty.is_integer(),
    }
}

/// `void *`, the generic object pointer (6.2.5p28): any object pointer
/// converts to and from it implicitly (6.3.2.3p1).
fn is_void_ptr(ty: &CType) -> bool {
    matches!(ty, CType::Ptr(inner) if **inner == CType::Void)
}

/// Pointer arithmetic steps by the pointee's size, so it needs a complete
/// object type (6.5.6p2); `void` has no size. GNU C's byte-stepping `void *`
/// arithmetic is an extension still to come.
fn check_steppable(ty: &CType, span: &Span) -> Result<()> {
    if is_void_ptr(ty) {
        return Err(span
            .clone()
            .into_error(anyhow!("arithmetic on `void *` is not yet supported (TBD)")));
    }
    Ok(())
}

/// A supported scalar, or an array (of any rank) of one.
fn supported_object(ty: &CType) -> bool {
    match ty {
        CType::Array(elem, _) => supported_object(elem),
        _ => supported_scalar(ty),
    }
}

/// An lvalue of array type is not *modifiable* (6.3.2.1p1), so it can't be
/// assigned, compound-assigned, or stepped; `*v` of a `void *` designates no
/// object at all.
fn check_modifiable(lv: &Expr) -> Result<()> {
    match lv.ty.as_ref().expect("operand annotated before use") {
        ty @ CType::Array(..) => Err(lv
            .span
            .clone()
            .into_error(anyhow!("array type `{ty}` is not assignable"))),
        CType::Void => Err(lv
            .span
            .clone()
            .into_error(anyhow!("invalid use of void expression"))),
        _ => Ok(()),
    }
}

/// The lvalues of the current subset (6.5.1): a named object or a
/// dereference. Parenthesised forms already collapsed in the parser.
fn is_lvalue(kind: &ExprKind) -> bool {
    matches!(kind, ExprKind::Ident { .. } | ExprKind::Deref { .. })
}

/// A null pointer constant (6.3.2.3p3): an integer constant expression with
/// value 0, or one cast to `void *`.
fn is_npc(e: &Expr) -> bool {
    let zero = |e: &Expr| {
        e.ty.as_ref().is_some_and(CType::is_integer) && matches!(const_eval_int(e), Ok(Some(0)))
    };
    match &e.kind {
        ExprKind::Cast { ty, expr, .. } if is_void_ptr(ty) => zero(expr),
        _ => zero(e),
    }
}

/// The simple-assignment constraint (6.5.16.1p1) for the pointer-involving
/// cases; arithmetic-to-arithmetic is always implicitly convertible and
/// passes through. Applied wherever conversion-as-if-by-assignment happens:
/// `=`, initializers, `return`, and call arguments. Erroring (not warning)
/// on the mismatches matches GCC 14+, where C23 hardened these.
fn check_assign(dst: &CType, src: &Expr) -> Result<()> {
    let sty = src.ty.as_ref().expect("operand checked before conversion");
    let ok = match (dst, sty) {
        // the same pointer type, or either side `void *` (every pointee here
        // is an object type)
        (CType::Ptr(_), CType::Ptr(_)) => dst == sty || is_void_ptr(dst) || is_void_ptr(sty),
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

/// Wrap the checked expression `e` in an implicit conversion to `ty`, unless
/// it already has that type.
fn convert(e: &mut Expr, ty: &CType) {
    if e.ty.as_ref() == Some(ty) {
        return;
    }
    let span = e.span.clone();
    let hole = Expr {
        kind: ExprKind::IntLit { value: 0, ty: CType::INT },
        ty: None,
        span,
    };
    let inner = Box::new(std::mem::replace(e, hole));
    e.kind = ExprKind::Convert { expr: inner };
    e.ty = Some(ty.clone());
}

/// Fold an integer constant expression (6.6p6) to its value, or `Ok(None)` if
/// `e` is not one. `e` must be checked: folding reads sema's types and
/// `Convert` nodes rather than deciding any of its own, so an `unsigned`
/// operand compares, divides, and shifts unsigned and wraps at its own width.
/// The seed of the HIR const-eval pass (HIR-CONST-1).
///
/// The value is canonical: the 64-bit extension of its type's bits, as
/// `convert_const` produces. An evaluation with undefined behavior (signed
/// overflow, division by zero, an out-of-range shift) breaks 6.6p4 and is an
/// error, unless it sits in an operand that is never evaluated (6.6p3): the
/// untaken `?:` arm, or a short-circuited `&&`/`||` operand.
pub(crate) fn const_eval_int(e: &Expr) -> Result<Option<i64>> {
    match fold(e, true) {
        Ok(v) => Ok(Some(v)),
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

/// Fold `e` to its canonical value. `live` is false inside an operand that is
/// never evaluated: it must still be an integer constant expression, but
/// undefined behavior in it is not an error and its value is unused.
fn fold(e: &Expr, live: bool) -> std::result::Result<i64, NoConst> {
    let ty = e.ty.as_ref().expect("sema checked the folded expression");
    // An operation with undefined behavior: an error when evaluated, a
    // placeholder value when not.
    let ub = |msg: String| {
        if live {
            Err(NoConst::Ub(e.span.clone().into_error(anyhow!("{msg}"))))
        } else {
            Ok(0)
        }
    };
    // A signed result computed exactly, or overflow if `ty` can't hold it.
    let exact = |r: i128| {
        if convert_const(r as i64, ty) as i128 == r {
            Ok(r as i64)
        } else {
            let msg = format!("integer overflow in constant expression of type `{ty}`");
            ub(msg)
        }
    };
    match &e.kind {
        ExprKind::IntLit { value, ty } => Ok(convert_const(*value as i64, ty)),
        // a conversion, explicit or implicit, to an integer type is permitted
        // (6.6p8); every leaf is an integer, so the operand is one too
        ExprKind::Cast { expr, .. } | ExprKind::Convert { expr } if ty.is_integer() => {
            Ok(convert_const(fold(expr, live)?, ty))
        }
        // the operand is already promoted to `ty`
        ExprKind::Unary { op, expr } => {
            let v = fold(expr, live)?;
            match op {
                UnOp::Neg if ty.is_signed() => exact(-(v as i128)),
                UnOp::Neg => Ok(convert_const(v.wrapping_neg(), ty)),
                UnOp::BitNot => Ok(convert_const(!v, ty)),
                UnOp::Not => Ok((v == 0) as i64),
            }
        }
        ExprKind::Binary { op: op @ (BinOp::LogAnd | BinOp::LogOr), lhs, rhs } => {
            // the right operand is evaluated only if the left doesn't decide
            let a = fold(lhs, live)?;
            let decided = (a != 0) == (*op == BinOp::LogOr);
            let b = fold(rhs, live && !decided)?;
            let r = if decided { a != 0 } else { b != 0 };
            Ok(r as i64)
        }
        ExprKind::Binary { op: op @ (BinOp::Shl | BinOp::Shr), lhs, rhs } => {
            // each operand is already promoted on its own, the left one to
            // `ty`; a count outside `ty`'s width is undefined (6.5.7p3)
            let a = fold(lhs, live)?;
            let n = fold(rhs, live)?;
            let count_signed = rhs.ty.as_ref().is_some_and(CType::is_signed);
            if (count_signed && n < 0) || n as u64 >= 8 * ty.size() as u64 {
                return ub(format!("shift count `{n}` is out of range for `{ty}`"));
            }
            match op {
                BinOp::Shl if !ty.is_signed() => Ok(convert_const(a << n, ty)),
                BinOp::Shl if a < 0 => ub(format!("left shift of negative value `{a}`")),
                BinOp::Shl => exact((a as i128) << n),
                _ if ty.is_signed() => Ok(a >> n),
                _ => Ok(((a as u64) >> n) as i64),
            }
        }
        ExprKind::Binary { op, lhs, rhs } => {
            // both operands are already converted to their common type, which
            // is also `ty` for the arithmetic and bitwise operators
            let a = fold(lhs, live)?;
            let b = fold(rhs, live)?;
            let signed = lhs.ty.as_ref().is_some_and(CType::is_signed);
            let cmp = |r: bool| Ok(r as i64);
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
                BinOp::Div | BinOp::Rem if b == 0 => ub("division by zero".into()),
                // `a % b` is undefined exactly when `a / b` overflows (6.5.5p6)
                BinOp::Div | BinOp::Rem if signed => {
                    let (a, b) = (a as i128, b as i128);
                    exact(a / b)?;
                    let r = if *op == BinOp::Div { a / b } else { a % b };
                    Ok(r as i64)
                }
                BinOp::Add if signed => exact(a as i128 + b as i128),
                BinOp::Sub if signed => exact(a as i128 - b as i128),
                BinOp::Mul if signed => exact(a as i128 * b as i128),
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
                    Ok(convert_const(r as i64, ty))
                }
            }
        }
        // only the taken arm is evaluated; both are already converted to `ty`
        ExprKind::Cond { cond, then, els } => {
            let c = fold(cond, live)?;
            let t = fold(then, live && c != 0)?;
            let v = fold(els, live && c == 0)?;
            Ok(if c != 0 { t } else { v })
        }
        // a comma operator may appear only where it is never evaluated (6.6p3)
        ExprKind::Comma { lhs, rhs } if !live => {
            fold(lhs, false)?;
            fold(rhs, false)
        }
        _ => Err(NoConst::NotIce),
    }
}
