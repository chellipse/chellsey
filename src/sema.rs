use std::collections::{HashMap, HashSet};

use anyhow::anyhow;

use crate::ast::{
    self, ArrayDim, BinOp, CType, Derived, Expr, ExprKind, ExtDeclKind, FuncHeader, FuncTy,
    InitDeclarator, IntTy, MAX_OBJECT_SIZE, PTRDIFF, ParsedType, Stmt, StmtKind, TranslationUnit,
    UnOp,
};
use crate::checked::{
    self, DeclInfo, DeclKind, ForInit, IntUnOp, LabelInfo, LabelKind, LocalDecl, LocalKind,
    LogicOp, Place, Program, ProgramInfo, PtrStepDir, ScalarTy, UpdateOp, ValExpr, ValExprKind,
    VoidExpr, VoidExprKind,
};
use crate::diagnostic::{Error, Span};
use crate::types::{DeclId, FuncId, IBinOp, IPred, LabelId};

type Result<T> = std::result::Result<T, Error>;

// One binding in a lexical ordinary-identifier scope (N3220 6.2.3). Functions
// carry the composite type visible in that scope (6.2.7p4), keeping block-scope
// refinements from leaking past their block while sharing one `FuncId`.
#[derive(Clone)]
enum ScopeEntry {
    Obj(DeclId),
    Func { id: FuncId, ty: FuncTy },
}

// Lexical scope stack for C's ordinary identifier name space (N3220 6.2.3):
// scope 0 is file scope and persists across the translation unit; prototype,
// function-body, block, and `for`-clause scopes nest above it (6.2.1).
struct OrdinaryScopes {
    scopes: Vec<HashMap<String, ScopeEntry>>,
}

impl OrdinaryScopes {
    fn new() -> Self {
        Self { scopes: vec![HashMap::new()] }
    }

    fn push(&mut self) {
        self.scopes.push(HashMap::new());
    }

    fn pop(&mut self) {
        debug_assert!(self.scopes.len() > 1, "cannot pop file scope");
        self.scopes.pop();
    }

    fn lookup(&self, name: &str) -> Option<&ScopeEntry> {
        self.scopes.iter().rev().find_map(|s| s.get(name))
    }

    fn lookup_current(&self, name: &str) -> Option<&ScopeEntry> {
        self.scopes.last().unwrap().get(name)
    }

    fn bind_obj(&mut self, name: String, id: DeclId) {
        let prev = self
            .scopes
            .last_mut()
            .unwrap()
            .insert(name, ScopeEntry::Obj(id));
        debug_assert!(
            prev.is_none(),
            "caller checks for same-scope conflicts before binding"
        );
    }

    fn bind_func(&mut self, name: String, id: FuncId, ty: FuncTy) {
        self.scopes
            .last_mut()
            .unwrap()
            .insert(name, ScopeEntry::Func { id, ty });
    }
}

// Per-switch accumulator: the promoted controlling type the case labels
// convert to, the converted case values seen so far (for duplicate
// detection), and whether a `default` label has appeared.
struct SwitchAcc {
    ty: IntTy,
    values: HashSet<i64>,
    has_default: bool,
}

// A checked scalar value paired with its full C type while sema still needs
// C-level type relations (compatibility, composite types, pointee layouts).
struct CheckedVal {
    expr: ValExpr,
    cty: CType,
    // Set for `(void *) expr` where `expr` is an integer constant 0 (6.3.2.3p3).
    is_void_ptr_npc: bool,
}

impl CheckedVal {
    fn plain(expr: ValExpr, cty: CType) -> Self {
        Self { expr, cty, is_void_ptr_npc: false }
    }

    /// A null pointer constant (6.3.2.3p3): an integer constant expression
    /// with value 0, or one cast to `void *`.
    fn is_npc(&self) -> bool {
        self.is_void_ptr_npc
            || (self.cty.is_integer() && matches!(const_eval_int(&self.expr), Ok(Some(0))))
    }
}

// A checked lvalue paired with its C type before lvalue conversion or decay.
struct CheckedPlace {
    place: Place,
    cty: CType,
    span: Span,
}

enum CheckedOptVal {
    Val(CheckedVal),
    Void(VoidExpr),
}

pub struct Sema {
    info: ProgramInfo,
    scopes: OrdinaryScopes,
    // External-linkage function entities across the translation unit
    // (N3220 6.2.2p5, 6.2.7p2): every declaration of a name denotes one
    // `FuncId`, even across disjoint block scopes.
    extern_funcs: HashMap<String, FuncId>,
    // How many loop bodies enclose the statement being checked; gates
    // `continue` and (with `switches`) `break` (6.8.6.2/3).
    loop_depth: u32,
    // The enclosing `switch` statements, innermost last; gates `case`/`default`
    // and detects duplicate cases and multiple defaults (6.8.4.2).
    switches: Vec<SwitchAcc>,
    // Label name space for the current function (6.2.1p3, 6.2.3), gathered
    // before the body walk so forward `goto`s resolve.
    labels: HashMap<String, LabelId>,
}

impl Default for Sema {
    fn default() -> Self {
        Self {
            info: ProgramInfo::default(),
            scopes: OrdinaryScopes::new(),
            extern_funcs: HashMap::new(),
            loop_depth: 0,
            switches: Vec::new(),
            labels: HashMap::new(),
        }
    }
}

impl Sema {
    pub fn new() -> Self {
        Self::default()
    }

    // N3220 6.2.7p4: each body sees the composite of declarations visible
    // at that point, not declarations later in the translation unit.
    pub fn analyze(mut self, unit: TranslationUnit) -> Result<Program> {
        let mut funcs = Vec::new();
        for decl in unit.decls {
            let span = decl.span;
            match decl.kind {
                ExtDeclKind::Decl(items) => {
                    for item in items {
                        let item_span = item.span.clone();
                        if let Some((header, header_span)) = split_func_declarator(item)? {
                            self.declare_func(header, false, &header_span)?;
                        } else {
                            return Err(item_span.into_error(anyhow!(
                                "file-scope variable declarations are not yet supported (TBD)"
                            )));
                        }
                    }
                }
                ExtDeclKind::FuncDef { header, body } => {
                    let (id, visible_ty, params) = self.declare_func(header, true, &span)?;
                    let (checked_body, body_span) =
                        self.check_func_body(id, &visible_ty.ret, &params, body)?;
                    funcs.push(checked::Function {
                        id,
                        ret: ScalarTy::from_ctype(&visible_ty.ret),
                        params,
                        body: checked_body,
                        body_span,
                    });
                }
            }
        }
        Ok(Program { info: self.info, funcs })
    }

    fn in_scope<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        self.scopes.push();
        let res = f(self);
        self.scopes.pop();
        res
    }

    fn check_func_body(
        &mut self,
        func: FuncId,
        ret: &CType,
        params: &[checked::Param],
        body: Stmt,
    ) -> Result<(Vec<checked::Stmt>, Span)> {
        // Parameters share the body's outermost scope (6.2.1p4), so its items
        // are checked in this scope rather than entering another.
        self.in_scope(|this| {
            this.bind_def_params(func, params);
            this.loop_depth = 0;
            this.labels.clear();
            this.collect_labels(&body, func)?;
            let body_span = body.span;
            let StmtKind::Compound(stmts) = body.kind else {
                unreachable!("a function body is a compound statement");
            };
            let mut checked = Vec::with_capacity(stmts.len());
            for stmt in stmts {
                checked.push(this.check_stmt(stmt, func, ret)?);
            }
            Ok((checked, body_span))
        })
    }

    // ----- signature collection & type resolution (D-4) --------------------

    // Single owner for function declarations and definitions at both file and
    // block scope (N3220 6.2.2p5, 6.2.7p2, 6.2.7p4, 6.9.2).
    //
    // Returns `(func_id, visible_ty, def_params)`:
    // - `visible_ty` is the composite of this declaration with any visible
    //   prior declaration of the same entity (6.2.7p4); its return type
    //   governs `return` in a definition (6.8.6.4p3) and its signature governs
    //   calls in the declaring scope.
    // - `def_params` keep each parameter's own declared (adjusted) type because
    //   parameters have no linkage (6.2.2p6), so 6.2.7p4 does not composite them.
    fn declare_func(
        &mut self,
        header: FuncHeader,
        defined: bool,
        span: &Span,
    ) -> Result<(FuncId, FuncTy, Vec<checked::Param>)> {
        let (ret, _) = self.resolve_type(header.ret)?;
        if matches!(ret, CType::Array(..)) {
            return Err(span.clone().into_error(anyhow!(
                "`{}` declared as a function returning an array",
                header.name
            )));
        }
        if matches!(ret, CType::Func(_)) {
            return Err(span.clone().into_error(anyhow!(
                "`{}` declared as a function returning a function",
                header.name
            )));
        }
        let (ty, params) = self.func_of(ret.clone(), header.params, header.varargs, span)?;
        check_function_pointer(&ret, span)?;
        if ret != CType::Void && !supported_scalar(&ret) {
            return Err(span
                .clone()
                .into_error(anyhow!("`{ret}` functions are not yet supported (TBD)")));
        }

        let name = header.name;
        if matches!(self.scopes.lookup_current(&name), Some(ScopeEntry::Obj(_))) {
            return Err(span
                .clone()
                .into_error(anyhow!("conflicting declaration of `{name}`")));
        }

        let (func_id, visible_ty) = match self.extern_funcs.get(&name).copied() {
            None => {
                let (_, func_id) =
                    self.info
                        .insert_func(name.clone(), ty.clone(), defined, span.clone());
                self.extern_funcs.insert(name.clone(), func_id);
                (func_id, ty)
            }
            Some(func_id) => {
                let prev = &mut self.info.funcs[func_id];
                let Some(entity_comp) = prev.ty.composite(&ty) else {
                    return Err(span
                        .clone()
                        .into_error(anyhow!("conflicting declaration of `{name}`")));
                };
                prev.ty = entity_comp;
                if defined {
                    if prev.defined {
                        return Err(span.clone().into_error(anyhow!("redefinition of `{name}`")));
                    }
                    prev.defined = true;
                }
                // Composite only with a lexically visible prior declaration of
                // the same function (6.2.7p4).
                let visible_ty = match self.scopes.lookup(&name) {
                    Some(ScopeEntry::Func { id, ty: prev_vis }) if *id == func_id => prev_vis
                        .composite(&ty)
                        .expect("visible declaration is compatible with entity composite"),
                    _ => ty,
                };
                (func_id, visible_ty)
            }
        };
        self.scopes.bind_func(name, func_id, visible_ty.clone());
        Ok((func_id, visible_ty, params))
    }

    // Promote the definition's parameter declarations into body-owned
    // parameters and bind named ones in the outermost scope (6.2.1p4, 6.9.2p6).
    fn bind_def_params(&mut self, func: FuncId, params: &[checked::Param]) {
        for (index, p) in params.iter().enumerate() {
            let decl = &mut self.info.decls[p.decl];
            let DeclKind::ProtoParam { ty } = &decl.kind else {
                unreachable!("func_of allocates prototype parameter declarations");
            };
            decl.kind = DeclKind::Param { func, index, ty: ty.clone() };
            if let Some(name) = decl.name.clone() {
                self.scopes.bind_obj(name, p.decl);
            }
        }
    }

    // N3220 6.7.6: construction is independent of the declaration's context.
    // Completeness is explicit so objects and elements can impose their own
    // constraints while pointers can name incomplete types.
    fn resolve_type(&mut self, parsed: ParsedType) -> Result<(CType, bool)> {
        let mut ty = parsed.base;
        for d in parsed.derived.into_iter().rev() {
            ty = match d {
                Derived::Ptr => CType::Ptr(Box::new(ty)),
                Derived::Array(dim) => self.array_of(ty, dim)?,
                Derived::Func { params, varargs, span } => {
                    let (fty, _) = self.func_of(ty, params, varargs, &span)?;
                    CType::Func(Box::new(fty))
                }
            };
        }
        let complete = ty.layout().is_some();
        Ok((ty, complete))
    }

    fn array_of(&mut self, elem: CType, dim: ArrayDim) -> Result<CType> {
        let span = dim.span;
        let err = |msg: &str| span.clone().into_error(anyhow!("{msg}"));
        if elem == CType::Void {
            return Err(err("declaration of an array of `void`"));
        }
        let Some(layout) = elem.layout() else {
            return Err(err("array type has incomplete element type"));
        };
        let n = self.array_size(dim.size)?;
        if let Some(n) = n
            && !layout
                .size
                .checked_mul(n)
                .is_some_and(|s| s <= MAX_OBJECT_SIZE)
        {
            return Err(err("size of array is too large"));
        }
        Ok(CType::Array(Box::new(elem), n))
    }

    fn func_of(
        &mut self,
        ret: CType,
        params: Vec<ast::Param>,
        varargs: bool,
        span: &Span,
    ) -> Result<(FuncTy, Vec<checked::Param>)> {
        if matches!(ret, CType::Array(..) | CType::Func(_)) {
            return Err(span
                .clone()
                .into_error(anyhow!("function returning an array or function")));
        }
        self.in_scope(|this| {
            let mut param_tys = Vec::with_capacity(params.len());
            let mut checked_params = Vec::with_capacity(params.len());
            for p in params {
                let (raw_ty, _) = this.resolve_type(p.ty)?;
                // Parameter adjustment (N3220 6.7.6.3p7–p8).
                let ty = match raw_ty {
                    CType::Array(elem, _) => CType::Ptr(elem),
                    CType::Func(_) => CType::Ptr(Box::new(raw_ty)),
                    other => other,
                };
                if ty == CType::Void {
                    return Err(p.span.into_error(anyhow!("parameter has `void` type")));
                }
                check_function_pointer(&ty, &p.span)?;
                if !supported_scalar(&ty) {
                    return Err(p
                        .span
                        .into_error(anyhow!("`{ty}` parameters are not yet supported (TBD)")));
                }
                let scalar = ScalarTy::from_ctype(&ty).expect("supported_scalar is a scalar");
                // One prototype scope per parameter list (6.2.1p4), where a
                // name is declared once (6.7p3). Unnamed parameters still
                // receive an identity and argument slot (6.9.1p6).
                if let Some(ref name) = p.name
                    && this.scopes.lookup_current(name).is_some()
                {
                    return Err(p
                        .span
                        .into_error(anyhow!("redeclaration of parameter `{name}`")));
                }
                let decl = this.info.decls.push(DeclInfo {
                    name: p.name.clone(),
                    kind: DeclKind::ProtoParam { ty: ty.clone() },
                    span: p.span,
                });
                if let Some(name) = p.name {
                    this.scopes.bind_obj(name, decl);
                }
                param_tys.push(ty);
                checked_params.push(checked::Param { decl, ty: scalar });
            }
            Ok((FuncTy { ret, params: param_tys, varargs }, checked_params))
        })
    }

    // N3220 6.7.6.2: an omitted bound is incomplete, not a zero bound.
    fn array_size(&mut self, size: Option<Expr>) -> Result<Option<u64>> {
        let Some(size) = size else {
            return Ok(None);
        };
        let checked = self.check_val(size)?;
        let err = |msg: &str| checked.expr.span.clone().into_error(anyhow!("{msg}"));
        let Some(ity) = checked.cty.int() else {
            return Err(err(&format!(
                "size of array has non-integer type `{}`",
                checked.cty
            )));
        };
        match const_eval_int(&checked.expr)? {
            Some(n) if ity.is_signed() && n < 0 => Err(err("size of array is negative")),
            Some(0) => Err(err("zero-length arrays are not yet supported (TBD)")),
            // canonical, so an unsigned size reads back as `u64`
            Some(n) => Ok(Some(n as u64)),
            None => Err(err("array size is not an integer constant expression \
                 (variable-length arrays are TBD)")),
        }
    }

    // ----- label gathering & statements ------------------------------------

    /// Gather every named label in a function body (function scope, not block
    /// scope — 6.2.1p3), assigning each its `LabelId` and diagnosing
    /// redefinitions. Run before the body walk so forward `goto`s resolve.
    fn collect_labels(&mut self, stmt: &Stmt, func: FuncId) -> Result<()> {
        match &stmt.kind {
            StmtKind::Label { kind, body } => {
                if let ast::LabelKind::Named(name) = kind {
                    if self.labels.contains_key(name) {
                        return Err(stmt
                            .span
                            .clone()
                            .into_error(anyhow!("redefinition of label `{name}`")));
                    }
                    let id = self.info.labels.push(LabelInfo {
                        name: name.clone(),
                        func,
                        span: stmt.span.clone(),
                    });
                    self.labels.insert(name.clone(), id);
                }
                if let Some(body) = body {
                    self.collect_labels(body, func)?;
                }
                Ok(())
            }
            StmtKind::Compound(stmts) => {
                for s in stmts {
                    self.collect_labels(s, func)?;
                }
                Ok(())
            }
            StmtKind::If { then, els, .. } => {
                self.collect_labels(then, func)?;
                if let Some(els) = els {
                    self.collect_labels(els, func)?;
                }
                Ok(())
            }
            StmtKind::While { body, .. }
            | StmtKind::DoWhile { body, .. }
            | StmtKind::Switch { body, .. } => self.collect_labels(body, func),
            StmtKind::For { init, body, .. } => {
                if let Some(init) = init {
                    self.collect_labels(init, func)?;
                }
                self.collect_labels(body, func)
            }
            _ => Ok(()),
        }
    }

    fn declare_locals(
        &mut self,
        func: FuncId,
        declarators: Vec<InitDeclarator>,
    ) -> Result<Vec<LocalDecl>> {
        let mut out = Vec::with_capacity(declarators.len());
        for item in declarators {
            if matches!(item.ty.derived.first(), Some(Derived::Func { .. })) {
                let (header, span) = split_func_declarator(item)?.expect("matched Func");
                self.declare_func(header, false, &span)?;
            } else {
                out.push(self.declare_local(func, item)?);
            }
        }
        Ok(out)
    }

    fn declare_local(&mut self, func: FuncId, item: InitDeclarator) -> Result<LocalDecl> {
        let (ty, complete) = self.resolve_type(item.ty)?;
        let name = item.name;
        check_function_pointer(&ty, &item.span)?;
        if !complete && matches!(ty, CType::Array(..)) {
            return Err(item
                .span
                .into_error(anyhow!("array size missing in `{name}`")));
        }
        // an object needs a complete type (6.7p7); `void` never is
        if ty == CType::Void {
            return Err(item
                .span
                .into_error(anyhow!("variable `{name}` declared `void`")));
        }
        if !supported_object(&ty) {
            return Err(item
                .span
                .into_error(anyhow!("`{ty}` locals are not yet supported (TBD)")));
        }
        if matches!(ty, CType::Array(..)) && item.init.is_some() {
            return Err(item
                .span
                .into_error(anyhow!("array initializers are not yet supported (TBD)")));
        }
        if self.scopes.lookup_current(&name).is_some() {
            return Err(item.span.into_error(anyhow!("redeclaration of `{name}`")));
        }
        // The name enters scope after its declarator and before its initializer
        // (6.2.1p7), so `int x = x;` resolves to this declaration.
        let decl = self.info.decls.push(DeclInfo {
            name: Some(name.clone()),
            kind: DeclKind::Local { func, ty: ty.clone() },
            span: item.span.clone(),
        });
        self.scopes.bind_obj(name, decl);

        let kind = match ty {
            CType::Array(..) => LocalKind::Array(ty.layout().expect("complete array has layout")),
            _ => {
                let scalar = ScalarTy::from_ctype(&ty).expect("supported non-array is scalar");
                let init = match item.init {
                    Some(init) => {
                        let v = self.check_val(init)?;
                        // initialization converts as assignment does (6.7.10p12)
                        Some(convert_assign(&ty, v)?)
                    }
                    None => None,
                };
                LocalKind::Scalar { ty: scalar, init }
            }
        };
        Ok(LocalDecl { decl, kind, span: item.span })
    }

    fn check_label(&mut self, kind: ast::LabelKind, span: &Span) -> Result<LabelKind> {
        match kind {
            ast::LabelKind::Case(value) => {
                if self.switches.is_empty() {
                    return Err(span
                        .clone()
                        .into_error(anyhow!("`case` label not within a switch")));
                }
                // The label converts to the promoted controlling type, the
                // type it dispatches in (6.8.4.2p5), and must be an integer
                // constant expression (p3).
                let checked = self.check_val(value)?;
                let span = checked.expr.span.clone();
                let acc = self.switches.last_mut().unwrap();
                let converted = convert_val(checked.expr, ScalarTy::Int(acc.ty));
                let Some(v) = const_eval_int(&converted)? else {
                    return Err(span
                        .into_error(anyhow!("case label is not an integer constant expression")));
                };
                // labels are distinct after that conversion (p3)
                if !acc.values.insert(v) {
                    return Err(span.into_error(anyhow!("duplicate case value `{v}`")));
                }
                Ok(LabelKind::Case(v))
            }
            ast::LabelKind::Default => {
                let Some(acc) = self.switches.last_mut() else {
                    return Err(span
                        .clone()
                        .into_error(anyhow!("`default` label not within a switch")));
                };
                if acc.has_default {
                    return Err(span
                        .clone()
                        .into_error(anyhow!("multiple `default` labels in one switch")));
                }
                acc.has_default = true;
                Ok(LabelKind::Default)
            }
            ast::LabelKind::Named(name) => Ok(LabelKind::Named(self.labels[&name])),
        }
    }

    fn check_stmt(&mut self, stmt: Stmt, func: FuncId, ret: &CType) -> Result<checked::Stmt> {
        let span = stmt.span;
        let kind = match stmt.kind {
            StmtKind::Compound(stmts) => {
                // a block opens a scope; its declarations vanish at the `}`
                let checked = self.in_scope(|this| {
                    stmts
                        .into_iter()
                        .map(|s| this.check_stmt(s, func, ret))
                        .collect::<Result<Vec<_>>>()
                })?;
                checked::StmtKind::Compound(checked)
            }
            StmtKind::Decl(decls) => {
                let locals = self.declare_locals(func, decls)?;
                if locals.is_empty() {
                    checked::StmtKind::Empty
                } else {
                    checked::StmtKind::Decls(locals)
                }
            }
            StmtKind::Expr(expr) => checked::StmtKind::Expr(self.check_void(expr)?),
            StmtKind::If { cond, then, els } => {
                let cond = self.check_val(cond)?.expr;
                let then = Box::new(self.check_stmt(*then, func, ret)?);
                let els = match els {
                    Some(e) => Some(Box::new(self.check_stmt(*e, func, ret)?)),
                    None => None,
                };
                checked::StmtKind::If { cond, then, els }
            }
            StmtKind::While { cond, body } => {
                let cond = self.check_val(cond)?.expr;
                let body = Box::new(self.check_loop_body(*body, func, ret)?);
                checked::StmtKind::While { cond, body }
            }
            StmtKind::DoWhile { body, cond } => {
                // Body first (it always runs once), then the controlling
                // expression, which lives in the enclosing scope.
                let body = Box::new(self.check_loop_body(*body, func, ret)?);
                let cond = self.check_val(cond)?.expr;
                checked::StmtKind::DoWhile { body, cond }
            }
            StmtKind::For { init, cond, step, body } => {
                self.check_for(init, cond, step, *body, func, ret)?
            }
            StmtKind::Switch { disc, body } => self.check_switch(disc, *body, func, ret)?,
            StmtKind::Break => {
                if self.loop_depth == 0 && self.switches.is_empty() {
                    return Err(span.into_error(anyhow!("`break` is not inside a loop or switch")));
                }
                checked::StmtKind::Break
            }
            StmtKind::Continue => {
                if self.loop_depth == 0 {
                    return Err(span.into_error(anyhow!("`continue` is not inside a loop")));
                }
                checked::StmtKind::Continue
            }
            StmtKind::Goto { label } => {
                let Some(&id) = self.labels.get(&label) else {
                    return Err(span.into_error(anyhow!("use of undeclared label `{label}`")));
                };
                checked::StmtKind::Goto(id)
            }
            StmtKind::Label { kind, body } => {
                let kind = self.check_label(kind, &span)?;
                let body = match body {
                    Some(b) => Some(Box::new(self.check_stmt(*b, func, ret)?)),
                    None => None,
                };
                checked::StmtKind::Label { kind, body }
            }
            StmtKind::Return(expr) => self.check_return(expr, ret, &span)?,
            StmtKind::Empty => checked::StmtKind::Empty,
        };
        Ok(checked::Stmt { kind, span })
    }

    fn check_loop_body(&mut self, body: Stmt, func: FuncId, ret: &CType) -> Result<checked::Stmt> {
        self.loop_depth += 1;
        let res = self.check_stmt(body, func, ret);
        self.loop_depth -= 1;
        res
    }

    fn check_for(
        &mut self,
        init: Option<Box<Stmt>>,
        cond: Option<Expr>,
        step: Option<Expr>,
        body: Stmt,
        func: FuncId,
        ret: &CType,
    ) -> Result<checked::StmtKind> {
        // The for clause opens a scope enclosing cond, step, and body
        // (6.8.5.3); the body's own block still nests inside it.
        self.in_scope(|this| {
            let init = match init {
                Some(init) => match init.kind {
                    StmtKind::Decl(decls) => {
                        let locals = this.declare_locals(func, decls)?;
                        if locals.is_empty() {
                            None
                        } else {
                            Some(ForInit::Decls(locals))
                        }
                    }
                    StmtKind::Expr(expr) => Some(ForInit::Expr(this.check_void(expr)?)),
                    _ => unreachable!("parser builds only decl or expr for `for` init"),
                },
                None => None,
            };
            let cond = match cond {
                Some(c) => Some(this.check_val(c)?.expr),
                None => None,
            };
            let step = match step {
                Some(s) => Some(this.check_void(s)?),
                None => None,
            };
            let body = Box::new(this.check_loop_body(body, func, ret)?);
            Ok(checked::StmtKind::For { init, cond, step, body })
        })
    }

    fn check_switch(
        &mut self,
        disc: Expr,
        body: Stmt,
        func: FuncId,
        ret: &CType,
    ) -> Result<checked::StmtKind> {
        // The controlling expression must have integer type (6.8.4.2p1);
        // `case`/`default` inside register against this switch.
        let checked = self.check_val(disc)?;
        let Some(ity) = checked.cty.int() else {
            return Err(checked
                .expr
                .span
                .into_error(anyhow!("switch quantity is not an integer")));
        };
        // it undergoes the integer promotions (6.8.4.2p5)
        let promoted = ity.promote();
        let disc = convert_val(checked.expr, ScalarTy::Int(promoted));
        self.switches
            .push(SwitchAcc { ty: promoted, values: HashSet::new(), has_default: false });
        let body = self.check_stmt(body, func, ret);
        self.switches.pop();
        Ok(checked::StmtKind::Switch { disc, disc_ty: promoted, body: Box::new(body?) })
    }

    fn check_return(
        &mut self,
        expr: Option<Expr>,
        ret: &CType,
        span: &Span,
    ) -> Result<checked::StmtKind> {
        match (expr, *ret == CType::Void) {
            (Some(expr), true) => {
                // ISO C forbids it outright (6.8.6.4p1); GNU C accepts a `void` operand
                let expr_span = expr.span.clone();
                let msg = match self.check_maybe_void(expr)? {
                    CheckedOptVal::Void(_) => {
                        "`return` of a `void` expression is not yet supported (TBD)"
                    }
                    CheckedOptVal::Val(_) => "`return` with a value in a function returning `void`",
                };
                Err(expr_span.into_error(anyhow!("{msg}")))
            }
            (Some(expr), false) => {
                let checked = self.check_val(expr)?;
                // converts to the return type as if by assignment (6.8.6.4p3)
                Ok(checked::StmtKind::Return(Some(convert_assign(
                    ret, checked,
                )?)))
            }
            (None, true) => Ok(checked::StmtKind::Return(None)),
            (None, false) => Err(span.clone().into_error(anyhow!(
                "`return;` with no value in a function returning `{ret}`"
            ))),
        }
    }

    // ----- expressions & value categories (D-6 / D-3) ----------------------

    /// Check an expression whose scalar value is used (6.3.2.2).
    fn check_val(&mut self, expr: Expr) -> Result<CheckedVal> {
        let span = expr.span.clone();
        match self.check_maybe_void(expr)? {
            CheckedOptVal::Val(v) => Ok(v),
            CheckedOptVal::Void(_) => {
                Err(span.into_error(anyhow!("void value not ignored as it ought to be")))
            }
        }
    }

    /// Check an expression evaluated strictly for its side effects (6.3.2.2).
    fn check_void(&mut self, expr: Expr) -> Result<VoidExpr> {
        match self.check_maybe_void(expr)? {
            CheckedOptVal::Void(v) => Ok(v),
            CheckedOptVal::Val(v) => {
                let span = v.expr.span.clone();
                Ok(VoidExpr { kind: VoidExprKind::Discard(v.expr), span })
            }
        }
    }

    /// Check an expression that must designate an lvalue (6.3.2.1): the operand
    /// of `&`, `=`, `op=`, or `++`/`--`. Does not perform lvalue conversion or
    /// array decay. Function designators are not lvalues (6.3.2.1p1), though
    /// `&` accepts them (6.5.4.2p1).
    fn check_place(
        &mut self,
        expr: Expr,
        non_lvalue_msg: &str,
        outer_span: &Span,
        allow_func: bool,
    ) -> Result<CheckedPlace> {
        let span = expr.span;
        match expr.kind {
            ExprKind::Ident { name } => match self.scopes.lookup(&name) {
                Some(ScopeEntry::Func { .. }) if !allow_func => {
                    Err(outer_span.clone().into_error(anyhow!("{non_lvalue_msg}")))
                }
                _ => self.check_ident(&name, span),
            },
            ExprKind::Deref { expr: inner } => self.check_deref(*inner, span),
            _ => Err(outer_span.clone().into_error(anyhow!("{non_lvalue_msg}"))),
        }
    }

    fn check_ident(&self, ident: &str, span: Span) -> Result<CheckedPlace> {
        let Some(entry) = self.scopes.lookup(ident) else {
            return Err(span.into_error(anyhow!("use of undeclared identifier `{ident}`")));
        };
        match *entry {
            ScopeEntry::Func { .. } => {
                Err(span.into_error(anyhow!("function designators are not yet supported (TBD)")))
            }
            ScopeEntry::Obj(decl_id) => {
                let ty = match &self.info.decls[decl_id].kind {
                    DeclKind::Param { ty, .. }
                    | DeclKind::ProtoParam { ty }
                    | DeclKind::Local { ty, .. } => ty.clone(),
                    DeclKind::Func(_) => unreachable!("Obj scope entries never hold functions"),
                };
                Ok(CheckedPlace { place: Place::Local(decl_id), cty: ty, span })
            }
        }
    }

    fn check_deref(&mut self, inner: Expr, span: Span) -> Result<CheckedPlace> {
        // `*a` on an array is `*&a[0]`: the operand has decayed
        let ptr = self.check_val(inner)?;
        match ptr.cty {
            // `*v` of a `void *` is a `void` designator (6.5.3.2p4),
            // good only to be discarded or have its address taken
            CType::Ptr(pointee) => {
                Ok(CheckedPlace { place: Place::Deref(Box::new(ptr.expr)), cty: *pointee, span })
            }
            other => Err(span.into_error(anyhow!(
                "invalid type argument of unary `*` (have `{other}`)"
            ))),
        }
    }

    /// Check an expression that may yield either a scalar value or `void`
    /// (6.3.2.2). Lvalues undergo explicit lvalue conversion or array decay
    /// (6.3.2.1p2–p3) in one place here.
    fn check_maybe_void(&mut self, expr: Expr) -> Result<CheckedOptVal> {
        let span = expr.span;
        match expr.kind {
            ExprKind::IntLit { value, ty } => Ok(CheckedOptVal::Val(CheckedVal::plain(
                ValExpr {
                    kind: ValExprKind::IntLit(value as i64),
                    ty: ScalarTy::Int(ty),
                    span,
                },
                CType::Int(ty),
            ))),
            ExprKind::Ident { name } => Ok(rvalue_conversion(self.check_ident(&name, span)?)),
            ExprKind::Deref { expr: inner } => {
                Ok(rvalue_conversion(self.check_deref(*inner, span)?))
            }
            ExprKind::AddrOf { expr: inner } => {
                // `&` needs an lvalue or function designator (6.5.4.2p1). `&*p`
                // cancels without an access (p3); an array operand keeps its type.
                let target =
                    self.check_place(*inner, "lvalue required as unary `&` operand", &span, true)?;
                let cty = CType::Ptr(Box::new(target.cty));
                let expr = ValExpr {
                    kind: ValExprKind::AddrOf(target.place),
                    ty: ScalarTy::Ptr,
                    span,
                };
                Ok(CheckedOptVal::Val(CheckedVal::plain(expr, cty)))
            }
            ExprKind::Call { callee, args } => self.check_call(&callee, args, span),
            ExprKind::Cond { cond, then, els } => self.check_cond(*cond, *then, *els, span),
            ExprKind::Comma { lhs, rhs } => {
                // `lhs` is evaluated and discarded; the result is `rhs` (6.5.17)
                let lhs = Box::new(self.check_void(*lhs)?);
                match self.check_maybe_void(*rhs)? {
                    CheckedOptVal::Void(rhs) => Ok(CheckedOptVal::Void(VoidExpr {
                        kind: VoidExprKind::Comma { lhs, rhs: Box::new(rhs) },
                        span,
                    })),
                    CheckedOptVal::Val(rhs) => {
                        let ty = rhs.expr.ty;
                        Ok(CheckedOptVal::Val(CheckedVal::plain(
                            ValExpr {
                                kind: ValExprKind::Comma { lhs, rhs: Box::new(rhs.expr) },
                                ty,
                                span,
                            },
                            rhs.cty,
                        )))
                    }
                }
            }
            ExprKind::Assign { lhs, rhs } => {
                let target =
                    self.check_place(*lhs, "left operand of `=` is not assignable", &span, false)?;
                let rhs = self.check_val(*rhs)?;
                let ty = check_modifiable(&target)?;
                let rhs = convert_assign(&target.cty, rhs)?;
                Ok(CheckedOptVal::Val(CheckedVal::plain(
                    ValExpr {
                        kind: ValExprKind::Assign { lhs: target.place, rhs: Box::new(rhs) },
                        ty,
                        span,
                    },
                    target.cty,
                )))
            }
            ExprKind::CompoundAssign { op, lhs, rhs } => {
                self.check_compound_assign(op, *lhs, *rhs, span)
            }
            ExprKind::IncDec { pre, inc, expr: inner } => {
                self.check_inc_dec(pre, inc, *inner, span)
            }
            ExprKind::Unary { op, expr: inner } => self.check_unary(op, *inner, span),
            ExprKind::Cast { ty, expr: inner } => self.check_cast(ty, *inner, span),
            ExprKind::Binary { op, lhs, rhs } => self.check_binary(op, *lhs, *rhs, span),
        }
    }

    fn check_call(&mut self, name: &str, args: Vec<Expr>, span: Span) -> Result<CheckedOptVal> {
        let (func_id, param_tys, varargs, ret) = match self.scopes.lookup(name) {
            Some(ScopeEntry::Func { id, ty }) => {
                (*id, ty.params.clone(), ty.varargs, ty.ret.clone())
            }
            Some(ScopeEntry::Obj(_)) => {
                return Err(span.into_error(anyhow!("called object `{name}` is not a function")));
            }
            None => {
                return Err(span.into_error(anyhow!("call to undeclared function `{name}`")));
            }
        };
        if args.len() < param_tys.len() || (!varargs && args.len() > param_tys.len()) {
            return Err(span.into_error(anyhow!(
                "`{name}` takes {} argument(s), but {} given",
                param_tys.len(),
                args.len()
            )));
        }
        let mut checked_args = Vec::with_capacity(args.len());
        for (arg, pty) in args.into_iter().zip(&param_tys) {
            let v = self.check_val(arg)?;
            // each argument converts to its parameter's type as if by assignment (6.5.2.2p4)
            checked_args.push(convert_assign(pty, v)?);
        }
        if ret == CType::Void {
            Ok(CheckedOptVal::Void(VoidExpr {
                kind: VoidExprKind::Call { callee: func_id, args: checked_args },
                span,
            }))
        } else {
            let ty = ScalarTy::from_ctype(&ret).expect("non-void function returns scalar");
            Ok(CheckedOptVal::Val(CheckedVal::plain(
                ValExpr {
                    kind: ValExprKind::Call { callee: func_id, args: checked_args },
                    ty,
                    span,
                },
                ret,
            )))
        }
    }

    fn check_cond(
        &mut self,
        cond: Expr,
        then: Expr,
        els: Expr,
        span: Span,
    ) -> Result<CheckedOptVal> {
        let cond = self.check_val(cond)?.expr;
        let then = self.check_maybe_void(then)?;
        let els = self.check_maybe_void(els)?;
        match (then, els) {
            (CheckedOptVal::Void(t), CheckedOptVal::Void(e)) => Ok(CheckedOptVal::Void(VoidExpr {
                kind: VoidExprKind::Cond { cond, then: Box::new(t), els: Box::new(e) },
                span,
            })),
            (CheckedOptVal::Void(_), CheckedOptVal::Val(v)) => Err(span.into_error(anyhow!(
                "type mismatch in conditional expression (`void` vs `{}`)",
                v.cty
            ))),
            (CheckedOptVal::Val(t), CheckedOptVal::Void(_)) => Err(span.into_error(anyhow!(
                "type mismatch in conditional expression (`{}` vs `void`)",
                t.cty
            ))),
            (CheckedOptVal::Val(t), CheckedOptVal::Val(v)) => {
                // Pointer arms take the composite pointer type, a null pointer
                // constant absorbed into the other, or `void *` (6.5.15p6);
                // arithmetic arms balance under UAC (p5).
                let cty = if t.cty.is_pointer() || v.cty.is_pointer() {
                    if let Some(common) = t.cty.composite(&v.cty) {
                        common
                    } else if t.cty.is_pointer() && v.is_npc() {
                        t.cty.clone()
                    } else if v.cty.is_pointer() && t.is_npc() {
                        v.cty.clone()
                    } else if t.cty.is_pointer()
                        && v.cty.is_pointer()
                        && (is_void_ptr(&t.cty) || is_void_ptr(&v.cty))
                    {
                        CType::Ptr(Box::new(CType::Void))
                    } else {
                        return Err(span.into_error(anyhow!(
                            "type mismatch in conditional expression (`{}` vs `{}`)",
                            t.cty,
                            v.cty
                        )));
                    }
                } else {
                    let (lt, rt) = (
                        t.cty.int().expect("non-pointer value is integer"),
                        v.cty.int().expect("non-pointer value is integer"),
                    );
                    CType::Int(IntTy::usual_arith(lt, rt))
                };
                let ty = ScalarTy::from_ctype(&cty).expect("conditional result is scalar");
                let then = Box::new(convert_val(t.expr, ty));
                let els = Box::new(convert_val(v.expr, ty));
                Ok(CheckedOptVal::Val(CheckedVal::plain(
                    ValExpr {
                        kind: ValExprKind::Cond { cond: Box::new(cond), then, els },
                        ty,
                        span,
                    },
                    cty,
                )))
            }
        }
    }

    fn check_compound_assign(
        &mut self,
        op: BinOp,
        lhs: Expr,
        rhs: Expr,
        span: Span,
    ) -> Result<CheckedOptVal> {
        let target = self.check_place(
            lhs,
            "left operand of compound assignment is not assignable",
            &span,
            false,
        )?;
        let rhs = self.check_val(rhs)?;
        let place_ty = check_modifiable(&target)?;
        let ok = if target.cty.is_pointer() {
            matches!(op, BinOp::Add | BinOp::Sub) && rhs.cty.is_integer()
        } else {
            !rhs.cty.is_pointer()
        };
        if !ok {
            return Err(span.into_error(anyhow!(
                "invalid operands to `{op}=` (`{}` and `{}`)",
                target.cty,
                rhs.cty
            )));
        }
        let update_op = if target.cty.is_pointer() {
            let elem_size = resolve_ptr_step(&target.cty, &span)?;
            let dir = if op == BinOp::Add {
                PtrStepDir::Add
            } else {
                PtrStepDir::Sub
            };
            UpdateOp::PtrStep { dir, elem_size, index: Box::new(rhs.expr) }
        } else {
            let l_ity = target.cty.int().expect("non-pointer scalar is integer");
            let r_ity = rhs.cty.int().expect("non-pointer scalar is integer");
            let (ibin, comp_ty, rhs_ty) = resolve_int_op(op, l_ity, r_ity);
            let rhs_expr = convert_val(rhs.expr, ScalarTy::Int(rhs_ty));
            UpdateOp::Int {
                op: ibin,
                comp_ty,
                to_comp: place_ty.conversion(ScalarTy::Int(comp_ty)),
                to_place: ScalarTy::Int(comp_ty).conversion(place_ty),
                rhs: Box::new(rhs_expr),
            }
        };
        Ok(CheckedOptVal::Val(CheckedVal::plain(
            ValExpr {
                kind: ValExprKind::Update { lhs: target.place, op: update_op, yield_old: false },
                ty: place_ty,
                span,
            },
            target.cty,
        )))
    }

    fn check_inc_dec(
        &mut self,
        pre: bool,
        inc: bool,
        inner: Expr,
        span: Span,
    ) -> Result<CheckedOptVal> {
        let target = self.check_place(
            inner,
            "operand of `++`/`--` is not a modifiable lvalue",
            &span,
            false,
        )?;
        let place_ty = check_modifiable(&target)?;
        let bin_op = if inc { BinOp::Add } else { BinOp::Sub };
        let update_op = if target.cty.is_pointer() {
            let elem_size = resolve_ptr_step(&target.cty, &span)?;
            let dir = if inc {
                PtrStepDir::Add
            } else {
                PtrStepDir::Sub
            };
            let one = ValExpr {
                kind: ValExprKind::IntLit(1),
                ty: ScalarTy::Int(IntTy::Int),
                span: span.clone(),
            };
            UpdateOp::PtrStep { dir, elem_size, index: Box::new(one) }
        } else {
            let l_ity = target.cty.int().expect("non-pointer scalar is integer");
            let (ibin, comp_ty, _) = resolve_int_op(bin_op, l_ity, IntTy::Int);
            let one = ValExpr {
                kind: ValExprKind::IntLit(1),
                ty: ScalarTy::Int(comp_ty),
                span: span.clone(),
            };
            UpdateOp::Int {
                op: ibin,
                comp_ty,
                to_comp: place_ty.conversion(ScalarTy::Int(comp_ty)),
                to_place: ScalarTy::Int(comp_ty).conversion(place_ty),
                rhs: Box::new(one),
            }
        };
        Ok(CheckedOptVal::Val(CheckedVal::plain(
            ValExpr {
                kind: ValExprKind::Update { lhs: target.place, op: update_op, yield_old: !pre },
                ty: place_ty,
                span,
            },
            target.cty,
        )))
    }

    fn check_unary(&mut self, op: UnOp, inner: Expr, span: Span) -> Result<CheckedOptVal> {
        let operand = self.check_val(inner)?;
        match op {
            // `+x`/`-x`/`~x` need arithmetic/integer operands and yield the promoted type (6.5.4.3).
            UnOp::Plus | UnOp::Neg | UnOp::BitNot => {
                let Some(ity) = operand.cty.int() else {
                    let msg = match op {
                        UnOp::Plus => format!(
                            "unary `+` requires an arithmetic operand (have `{}`)",
                            operand.cty
                        ),
                        UnOp::Neg | UnOp::BitNot => {
                            format!("wrong type argument (`{}`) to unary `-`/`~`", operand.cty)
                        }
                        UnOp::Not => unreachable!(),
                    };
                    return Err(span.into_error(anyhow!("{msg}")));
                };
                let promoted = ity.promote();
                let expr = convert_val(operand.expr, ScalarTy::Int(promoted));
                let val = match op {
                    UnOp::Plus => ValExpr { span, ..expr },
                    UnOp::Neg => ValExpr {
                        kind: ValExprKind::IntUn {
                            op: IntUnOp::Neg,
                            ty: promoted,
                            expr: Box::new(expr),
                        },
                        ty: ScalarTy::Int(promoted),
                        span,
                    },
                    UnOp::BitNot => ValExpr {
                        kind: ValExprKind::IntUn {
                            op: IntUnOp::BitNot,
                            ty: promoted,
                            expr: Box::new(expr),
                        },
                        ty: ScalarTy::Int(promoted),
                        span,
                    },
                    UnOp::Not => unreachable!(),
                };
                Ok(CheckedOptVal::Val(CheckedVal::plain(
                    val,
                    CType::Int(promoted),
                )))
            }
            // `!` accepts any scalar (a pointer tests against null) and yields a 0/1 `int`
            UnOp::Not => Ok(CheckedOptVal::Val(CheckedVal::plain(
                ValExpr {
                    kind: ValExprKind::LogNot(Box::new(operand.expr)),
                    ty: ScalarTy::Int(IntTy::Int),
                    span,
                },
                CType::INT,
            ))),
        }
    }

    fn check_cast(&mut self, parsed: ParsedType, inner: Expr, span: Span) -> Result<CheckedOptVal> {
        let (ty, _) = self.resolve_type(parsed)?;
        if matches!(ty, CType::Func(_)) {
            return Err(span.into_error(anyhow!("cast specifies function type")));
        }
        check_function_pointer(&ty, &span)?;
        // a cast to `void` discards its operand's value, if any (6.3.2.2)
        if ty == CType::Void {
            let inner = self.check_void(inner)?;
            return Ok(CheckedOptVal::Void(VoidExpr {
                kind: VoidExprKind::Cast(Box::new(inner)),
                span,
            }));
        }
        let operand = self.check_val(inner)?;
        if let CType::Array(..) = ty {
            return Err(span.into_error(anyhow!("cast specifies array type `{ty}`")));
        }
        if !supported_scalar(&ty) {
            return Err(span.into_error(anyhow!("cast to `{ty}` is not yet supported (TBD)")));
        }
        let is_void_ptr_npc = is_void_ptr(&ty)
            && operand.cty.is_integer()
            && matches!(const_eval_int(&operand.expr), Ok(Some(0)));
        let target = ScalarTy::from_ctype(&ty).expect("supported_scalar is scalar");
        let conv = operand.expr.ty.conversion(target);
        let expr = ValExpr {
            kind: ValExprKind::Convert { expr: Box::new(operand.expr), conv },
            ty: target,
            span,
        };
        Ok(CheckedOptVal::Val(CheckedVal {
            expr,
            cty: ty,
            is_void_ptr_npc,
        }))
    }

    fn check_binary(
        &mut self,
        op: BinOp,
        lhs: Expr,
        rhs: Expr,
        span: Span,
    ) -> Result<CheckedOptVal> {
        let l = self.check_val(lhs)?;
        let r = self.check_val(rhs)?;

        if matches!(op, BinOp::LogAnd | BinOp::LogOr) {
            let logic = if op == BinOp::LogAnd {
                LogicOp::And
            } else {
                LogicOp::Or
            };
            return Ok(CheckedOptVal::Val(CheckedVal::plain(
                ValExpr {
                    kind: ValExprKind::Logic {
                        op: logic,
                        lhs: Box::new(l.expr),
                        rhs: Box::new(r.expr),
                    },
                    ty: ScalarTy::Int(IntTy::Int),
                    span,
                },
                CType::INT,
            )));
        }

        if l.cty.is_pointer() || r.cty.is_pointer() {
            return self.check_ptr_binary(op, l, r, span);
        }

        let (l_ity, r_ity) = (
            l.cty.int().expect("non-pointer value is integer"),
            r.cty.int().expect("non-pointer value is integer"),
        );

        if is_comparison(op) {
            let common = IntTy::usual_arith(l_ity, r_ity);
            let operand_ty = ScalarTy::Int(common);
            let pred = resolve_cmp_pred(op, common.is_signed());
            let lhs = Box::new(convert_val(l.expr, operand_ty));
            let rhs = Box::new(convert_val(r.expr, operand_ty));
            return Ok(CheckedOptVal::Val(CheckedVal::plain(
                ValExpr {
                    kind: ValExprKind::Cmp { pred, operand_ty, lhs, rhs },
                    ty: ScalarTy::Int(IntTy::Int),
                    span,
                },
                CType::INT,
            )));
        }

        let (ibin, comp_ty, rhs_ty) = resolve_int_op(op, l_ity, r_ity);
        let lhs = Box::new(convert_val(l.expr, ScalarTy::Int(comp_ty)));
        let rhs = Box::new(convert_val(r.expr, ScalarTy::Int(rhs_ty)));
        Ok(CheckedOptVal::Val(CheckedVal::plain(
            ValExpr {
                kind: ValExprKind::IntBin { op: ibin, ty: comp_ty, lhs, rhs },
                ty: ScalarTy::Int(comp_ty),
                span,
            },
            CType::Int(comp_ty),
        )))
    }

    fn check_ptr_binary(
        &mut self,
        op: BinOp,
        l: CheckedVal,
        r: CheckedVal,
        span: Span,
    ) -> Result<CheckedOptVal> {
        if is_comparison(op) {
            let (lhs, rhs) = match op {
                BinOp::Eq | BinOp::Ne if l.cty.compatible(&r.cty) => (l.expr, r.expr),
                BinOp::Eq | BinOp::Ne if r.cty.is_pointer() && l.is_npc() => {
                    (convert_val(l.expr, ScalarTy::Ptr), r.expr)
                }
                BinOp::Eq | BinOp::Ne if l.cty.is_pointer() && r.is_npc() => {
                    (l.expr, convert_val(r.expr, ScalarTy::Ptr))
                }
                BinOp::Eq | BinOp::Ne
                    if l.cty.is_pointer()
                        && r.cty.is_pointer()
                        && (is_void_ptr(&l.cty) || is_void_ptr(&r.cty)) =>
                {
                    (l.expr, r.expr)
                }
                BinOp::Lt | BinOp::Gt | BinOp::Le | BinOp::Ge if l.cty.compatible(&r.cty) => {
                    (l.expr, r.expr)
                }
                _ => {
                    return Err(span.into_error(anyhow!(
                        "comparison of incompatible types `{}` and `{}`",
                        l.cty,
                        r.cty
                    )));
                }
            };
            // Pointers compare as unsigned addresses (6.5.8, 6.5.9).
            let pred = resolve_cmp_pred(op, false);
            return Ok(CheckedOptVal::Val(CheckedVal::plain(
                ValExpr {
                    kind: ValExprKind::Cmp {
                        pred,
                        operand_ty: ScalarTy::Ptr,
                        lhs: Box::new(lhs),
                        rhs: Box::new(rhs),
                    },
                    ty: ScalarTy::Int(IntTy::Int),
                    span,
                },
                CType::INT,
            )));
        }

        match op {
            BinOp::Add if l.cty.is_pointer() && r.cty.is_integer() => {
                let elem_size = resolve_ptr_step(&l.cty, &span)?;
                Ok(CheckedOptVal::Val(CheckedVal::plain(
                    ValExpr {
                        kind: ValExprKind::PtrStep {
                            ptr: Box::new(l.expr),
                            index: Box::new(r.expr),
                            dir: PtrStepDir::Add,
                            elem_size,
                            index_first: false,
                        },
                        ty: ScalarTy::Ptr,
                        span,
                    },
                    l.cty,
                )))
            }
            BinOp::Add if l.cty.is_integer() && r.cty.is_pointer() => {
                let elem_size = resolve_ptr_step(&r.cty, &span)?;
                Ok(CheckedOptVal::Val(CheckedVal::plain(
                    ValExpr {
                        kind: ValExprKind::PtrStep {
                            ptr: Box::new(r.expr),
                            index: Box::new(l.expr),
                            dir: PtrStepDir::Add,
                            elem_size,
                            index_first: true,
                        },
                        ty: ScalarTy::Ptr,
                        span,
                    },
                    r.cty,
                )))
            }
            BinOp::Sub if l.cty.is_pointer() && r.cty.is_integer() => {
                let elem_size = resolve_ptr_step(&l.cty, &span)?;
                Ok(CheckedOptVal::Val(CheckedVal::plain(
                    ValExpr {
                        kind: ValExprKind::PtrStep {
                            ptr: Box::new(l.expr),
                            index: Box::new(r.expr),
                            dir: PtrStepDir::Sub,
                            elem_size,
                            index_first: false,
                        },
                        ty: ScalarTy::Ptr,
                        span,
                    },
                    l.cty,
                )))
            }
            BinOp::Sub if l.cty.is_pointer() && l.cty.compatible(&r.cty) => {
                // Both sides must point to complete types even when compatible
                // (e.g. `int (*)[3]` minus `int (*)[]`).
                let elem_size = resolve_ptr_step(&l.cty, &span)?;
                resolve_ptr_step(&r.cty, &span)?;
                Ok(CheckedOptVal::Val(CheckedVal::plain(
                    ValExpr {
                        kind: ValExprKind::PtrDiff {
                            lhs: Box::new(l.expr),
                            rhs: Box::new(r.expr),
                            elem_size,
                        },
                        ty: ScalarTy::Int(PTRDIFF),
                        span,
                    },
                    CType::Int(PTRDIFF),
                )))
            }
            _ => Err(span.into_error(anyhow!(
                "invalid operands to binary `{op}` (`{}` and `{}`)",
                l.cty,
                r.cty
            ))),
        }
    }
}

// ----- semantic rules: single authoritative owners -------------------------

/// Extract a function header from a declarator whose outermost derivation is a
/// function, rejecting initializers on functions (N3220 6.7.10p2). Returns
/// `Ok(None)` when the declarator declares an object instead.
fn split_func_declarator(mut item: InitDeclarator) -> Result<Option<(FuncHeader, Span)>> {
    if !matches!(item.ty.derived.first(), Some(Derived::Func { .. })) {
        return Ok(None);
    }
    if item.init.is_some() {
        return Err(item.span.into_error(anyhow!(
            "function `{}` cannot have an initializer",
            item.name
        )));
    }
    let Derived::Func { params, varargs, .. } = item.ty.derived.remove(0) else {
        unreachable!("just matched");
    };
    Ok(Some((
        FuncHeader { ret: item.ty, name: item.name, params, varargs },
        item.span,
    )))
}

/// Explicit value-category conversion of an lvalue (N3220 6.3.2.1):
/// scalar lvalues undergo lvalue conversion (`Load`), arrays decay to a
/// pointer to their first element (`ArrayDecay`), and `*v` of a `void *`
/// evaluates only the pointer (`Discard`).
fn rvalue_conversion(target: CheckedPlace) -> CheckedOptVal {
    let span = target.span;
    match target.cty {
        CType::Void => {
            let Place::Deref(ptr) = target.place else {
                unreachable!("only dereference of `void *` designates `void`");
            };
            CheckedOptVal::Void(VoidExpr { kind: VoidExprKind::Discard(*ptr), span })
        }
        CType::Array(elem, _) => CheckedOptVal::Val(CheckedVal::plain(
            ValExpr {
                kind: ValExprKind::ArrayDecay(target.place),
                ty: ScalarTy::Ptr,
                span,
            },
            CType::Ptr(elem),
        )),
        cty => {
            let ty = ScalarTy::from_ctype(&cty).expect("object lvalue is scalar");
            CheckedOptVal::Val(CheckedVal::plain(
                ValExpr { kind: ValExprKind::Load(target.place), ty, span },
                cty,
            ))
        }
    }
}

/// Convert a checked scalar expression to `to`, inserting an explicit
/// `Convert` node whenever its scalar type changes.
fn convert_val(expr: ValExpr, to: ScalarTy) -> ValExpr {
    if expr.ty == to {
        return expr;
    }
    let span = expr.span.clone();
    let conv = expr.ty.conversion(to);
    ValExpr {
        kind: ValExprKind::Convert { expr: Box::new(expr), conv },
        ty: to,
        span,
    }
}

/// The simple-assignment constraint and conversion (6.5.16.1p1), shared by
/// `=`, initializers, `return`, and call arguments. Erroring (not warning) on
/// pointer mismatches matches GCC 14+, where C23 hardened these.
fn convert_assign(dst: &CType, src: CheckedVal) -> Result<ValExpr> {
    let ok = match (dst, &src.cty) {
        (CType::Ptr(_), CType::Ptr(_)) => {
            dst.compatible(&src.cty) || is_void_ptr(dst) || is_void_ptr(&src.cty)
        }
        // a null pointer constant converts to any pointer type (6.3.2.3p3)
        (CType::Ptr(_), _) => src.is_npc(),
        // a pointer assigns to `bool` (the `!= 0` test) but no other integer
        (&CType::BOOL, CType::Ptr(_)) => true,
        (_, CType::Ptr(_)) => false,
        _ => true,
    };
    if !ok {
        return Err(src.expr.span.into_error(anyhow!(
            "incompatible types assigning `{}` to `{dst}`",
            src.cty
        )));
    }
    let target = ScalarTy::from_ctype(dst).expect("assignment target is scalar");
    Ok(convert_val(src.expr, target))
}

/// Resolve an integer arithmetic, bitwise, or shift operator once for both
/// binary expressions and compound/inc-dec updates (6.3.1.8, 6.5.7p3).
/// Returns `(resolved_op, computation_ty, rhs_target_ty)`.
fn resolve_int_op(op: BinOp, l: IntTy, r: IntTy) -> (IBinOp, IntTy, IntTy) {
    let (comp_ty, rhs_ty) = match op {
        BinOp::Shl | BinOp::Shr => (l.promote(), r.promote()),
        _ => {
            let common = IntTy::usual_arith(l, r);
            (common, common)
        }
    };
    let signed = comp_ty.is_signed();
    let ibin = match op {
        BinOp::Add => IBinOp::Add,
        BinOp::Sub => IBinOp::Sub,
        BinOp::Mul => IBinOp::Mul,
        BinOp::Div if signed => IBinOp::SDiv,
        BinOp::Div => IBinOp::UDiv,
        BinOp::Rem if signed => IBinOp::SRem,
        BinOp::Rem => IBinOp::URem,
        BinOp::BitAnd => IBinOp::And,
        BinOp::BitOr => IBinOp::Or,
        BinOp::BitXor => IBinOp::Xor,
        BinOp::Shl => IBinOp::Shl,
        BinOp::Shr if signed => IBinOp::AShr,
        BinOp::Shr => IBinOp::LShr,
        _ => unreachable!("non-arithmetic op `{op}` passed to resolve_int_op"),
    };
    (ibin, comp_ty, rhs_ty)
}

fn is_comparison(op: BinOp) -> bool {
    matches!(
        op,
        BinOp::Lt | BinOp::Gt | BinOp::Le | BinOp::Ge | BinOp::Eq | BinOp::Ne
    )
}

fn resolve_cmp_pred(op: BinOp, signed: bool) -> IPred {
    match op {
        BinOp::Lt if signed => IPred::SLt,
        BinOp::Lt => IPred::ULt,
        BinOp::Gt if signed => IPred::SGt,
        BinOp::Gt => IPred::UGt,
        BinOp::Le if signed => IPred::SLe,
        BinOp::Le => IPred::ULe,
        BinOp::Ge if signed => IPred::SGe,
        BinOp::Ge => IPred::UGe,
        BinOp::Eq => IPred::Eq,
        BinOp::Ne => IPred::Ne,
        _ => unreachable!("non-comparison op `{op}` passed to resolve_cmp_pred"),
    }
}

/// Check that a pointer points to a complete object type (6.5.6p2) and return
/// its element stride in bytes. Shared by `+`, `-`, `+=`, `-=`, `++`, `--`.
fn resolve_ptr_step(ty: &CType, span: &Span) -> Result<i64> {
    if is_void_ptr(ty) {
        return Err(span
            .clone()
            .into_error(anyhow!("arithmetic on `void *` is not yet supported (TBD)")));
    }
    let Some(layout) = ty.pointee().and_then(CType::layout) else {
        return Err(span
            .clone()
            .into_error(anyhow!("arithmetic on pointer to incomplete type")));
    };
    Ok(layout.size as i64)
}

// Function types are represented for declarator constraints and compatibility;
// calling through their pointers remains outside the supported subset.
fn check_function_pointer(ty: &CType, span: &Span) -> Result<()> {
    match ty {
        CType::Func(_) => Err(span
            .clone()
            .into_error(anyhow!("function pointers are not yet supported (TBD)"))),
        CType::Ptr(inner) | CType::Array(inner, _) => check_function_pointer(inner, span),
        _ => Ok(()),
    }
}

/// Is this scalar type in the currently-modelled subset? The full integer
/// family (`bool`..`long long`, both signednesses) and pointers to `void` or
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
fn check_modifiable(lv: &CheckedPlace) -> Result<ScalarTy> {
    match &lv.cty {
        ty @ CType::Array(..) => Err(lv
            .span
            .clone()
            .into_error(anyhow!("array type `{ty}` is not assignable"))),
        CType::Void => Err(lv
            .span
            .clone()
            .into_error(anyhow!("invalid use of void expression"))),
        other => Ok(ScalarTy::from_ctype(other).expect("modifiable lvalue is scalar")),
    }
}

// ----- constant evaluation over checked operations (D-12) ------------------

/// Fold a checked integer constant expression (6.6p6) to its canonical 64-bit
/// value, or `Ok(None)` if `e` is not an ICE. Consumes the resolved operators
/// and `Conv` nodes produced by sema without re-running C typing rules.
fn const_eval_int(e: &ValExpr) -> Result<Option<i64>> {
    match fold(e, true) {
        Ok(v) => Ok(Some(v)),
        Err(NoConst::NotIce) => Ok(None),
        Err(NoConst::Ub(err)) => Err(err),
    }
}

enum NoConst {
    NotIce,
    Ub(Error),
}

/// Fold `e` to its canonical value. `live` is false inside an operand that is
/// never evaluated (6.6p3): it must still be an integer constant expression,
/// but undefined behavior in it is not an error and its value is unused.
fn fold(e: &ValExpr, live: bool) -> std::result::Result<i64, NoConst> {
    // an integer constant expression has integer type (6.6p8)
    let Some(ity) = e.ty.int() else {
        return Err(NoConst::NotIce);
    };
    let wrap = |v: i64| ity.wrap().apply(v);
    let ub = |msg: String| {
        if live {
            Err(NoConst::Ub(e.span.clone().into_error(anyhow!("{msg}"))))
        } else {
            Ok(0)
        }
    };
    let exact = |r: i128| {
        if wrap(r as i64) as i128 == r {
            Ok(r as i64)
        } else {
            ub(format!(
                "integer overflow in constant expression of type `{ity}`"
            ))
        }
    };

    match &e.kind {
        ValExprKind::IntLit(v) => Ok(*v),
        // Only integer operands fold; pointer-to-integer casts fail in the recursive call (6.6p8).
        ValExprKind::Convert { expr, conv } => Ok(conv.apply(fold(expr, live)?)),
        ValExprKind::IntUn { op, ty, expr } => {
            let v = fold(expr, live)?;
            match op {
                IntUnOp::Neg if ty.is_signed() => exact(-(v as i128)),
                IntUnOp::Neg => Ok(wrap(v.wrapping_neg())),
                IntUnOp::BitNot => Ok(wrap(!v)),
            }
        }
        ValExprKind::LogNot(expr) => Ok((fold(expr, live)? == 0) as i64),
        ValExprKind::Logic { op, lhs, rhs } => {
            let a = fold(lhs, live)?;
            let decided = (a != 0) == (*op == LogicOp::Or);
            let b = fold(rhs, live && !decided)?;
            let r = if decided { a != 0 } else { b != 0 };
            Ok(r as i64)
        }
        ValExprKind::Cmp { pred, lhs, rhs, .. } => {
            let a = fold(lhs, live)?;
            let b = fold(rhs, live)?;
            let r = match pred {
                IPred::Eq => a == b,
                IPred::Ne => a != b,
                IPred::SLt => a < b,
                IPred::SLe => a <= b,
                IPred::SGt => a > b,
                IPred::SGe => a >= b,
                IPred::ULt => (a as u64) < (b as u64),
                IPred::ULe => (a as u64) <= (b as u64),
                IPred::UGt => (a as u64) > (b as u64),
                IPred::UGe => (a as u64) >= (b as u64),
            };
            Ok(r as i64)
        }
        ValExprKind::IntBin { op, ty, lhs, rhs } => {
            let a = fold(lhs, live)?;
            let b = fold(rhs, live)?;
            match op {
                IBinOp::Shl | IBinOp::AShr | IBinOp::LShr => {
                    if (rhs.ty.is_signed() && b < 0) || b as u64 >= u64::from(ty.bits()) {
                        return ub(format!("shift count `{b}` is out of range for `{ty}`"));
                    }
                    match op {
                        IBinOp::Shl if !ty.is_signed() => Ok(wrap(a << b)),
                        IBinOp::Shl if a < 0 => ub(format!("left shift of negative value `{a}`")),
                        IBinOp::Shl => exact((a as i128) << b),
                        IBinOp::AShr => Ok(a >> b),
                        IBinOp::LShr => Ok(((a as u64) >> b) as i64),
                        _ => unreachable!(),
                    }
                }
                IBinOp::SDiv | IBinOp::UDiv | IBinOp::SRem | IBinOp::URem if b == 0 => {
                    ub("division by zero".into())
                }
                // `a % b` is undefined exactly when `a / b` overflows (6.5.5p6)
                IBinOp::SDiv | IBinOp::SRem => {
                    let (a, b) = (a as i128, b as i128);
                    exact(a / b)?;
                    Ok(if *op == IBinOp::SDiv { a / b } else { a % b } as i64)
                }
                IBinOp::UDiv => Ok(wrap(((a as u64) / (b as u64)) as i64)),
                IBinOp::URem => Ok(wrap(((a as u64) % (b as u64)) as i64)),
                IBinOp::Add if ty.is_signed() => exact(a as i128 + b as i128),
                IBinOp::Sub if ty.is_signed() => exact(a as i128 - b as i128),
                IBinOp::Mul if ty.is_signed() => exact(a as i128 * b as i128),
                IBinOp::Add => Ok(wrap((a as u64).wrapping_add(b as u64) as i64)),
                IBinOp::Sub => Ok(wrap((a as u64).wrapping_sub(b as u64) as i64)),
                IBinOp::Mul => Ok(wrap((a as u64).wrapping_mul(b as u64) as i64)),
                IBinOp::And => Ok(wrap(((a as u64) & (b as u64)) as i64)),
                IBinOp::Or => Ok(wrap(((a as u64) | (b as u64)) as i64)),
                IBinOp::Xor => Ok(wrap(((a as u64) ^ (b as u64)) as i64)),
            }
        }
        ValExprKind::Cond { cond, then, els } => {
            let c = fold(cond, live)?;
            let t = fold(then, live && c != 0)?;
            let v = fold(els, live && c == 0)?;
            Ok(if c != 0 { t } else { v })
        }
        // a comma operator may appear only where it is never evaluated (6.6p3)
        ValExprKind::Comma { lhs, rhs } if !live => {
            fold_untaken_void(lhs)?;
            fold(rhs, false)
        }
        _ => Err(NoConst::NotIce),
    }
}

fn fold_untaken_void(v: &VoidExpr) -> std::result::Result<(), NoConst> {
    match &v.kind {
        VoidExprKind::Discard(expr) => fold(expr, false).map(|_| ()),
        VoidExprKind::Comma { lhs, rhs } => {
            fold_untaken_void(lhs)?;
            fold_untaken_void(rhs)
        }
        _ => Err(NoConst::NotIce),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::Conv;
    use crate::types::CastKind;
    use crate::{ast::Parser, diagnostic::SourceManager, lexer::Lexer};

    fn analyze(source: &str) -> Result<Program> {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT_FILE: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "chellsey-sema-{}-{}.c",
            std::process::id(),
            NEXT_FILE.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::write(&path, source).unwrap();
        let sources = SourceManager::new();
        let tokens = Lexer::new(&sources).lex(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        let unit = Parser::new(tokens).parse().unwrap();
        Sema::new().analyze(unit)
    }

    #[test]
    fn redeclared_function_shares_one_func_and_decl_id() {
        let program = analyze(
            "int (*f(int (*p)[3]))[];
             int (*f(int (*p)[]))[3] { return p; }
             int main(void) { int a[3]; a[0] = 7; return (*f(&a))[0]; }",
        )
        .unwrap();

        assert_eq!(program.funcs.len(), 2);
        assert_eq!(program.info.funcs.len(), 2);
        let f_def = &program.funcs[0];
        let f_id = f_def.id;

        let sig = &program.info.funcs[f_id];
        assert!(sig.defined);
        assert_eq!(sig.name, "f");
        assert_eq!(program.info.decls[sig.decl].kind, DeclKind::Func(f_id));
        let expected_arr_ptr = CType::Ptr(Box::new(CType::Array(Box::new(CType::INT), Some(3))));
        assert_eq!(sig.ty.ret, expected_arr_ptr);
        assert_eq!(sig.ty.params, vec![expected_arr_ptr]);

        // Prototype and definition parameters are distinct declarations; only
        // the definition's parameter carries storage.
        let def_p = f_def.params[0].decl;
        let proto_p = program
            .info
            .decls
            .iter()
            .find_map(|(id, info)| matches!(info.kind, DeclKind::ProtoParam { .. }).then_some(id))
            .expect("prototype parameter recorded");
        assert_ne!(proto_p, def_p);
        assert!(program.info.decls[proto_p].object_ty().is_none());
        assert!(matches!(
            program.info.decls[def_p].kind,
            DeclKind::Param { func, index: 0, .. } if func == f_id
        ));
        assert!(program.info.decls[def_p].object_ty().is_some());

        // The call inside `main` resolves to that same `FuncId`, with explicit
        // `Load`, `PtrStep`, and `ArrayDecay` nodes.
        let main_def = &program.funcs[1];
        let checked::StmtKind::Return(Some(ret_expr)) = &main_def.body[2].kind else {
            panic!("expected return");
        };
        let ValExprKind::Load(Place::Deref(step)) = &ret_expr.kind else {
            panic!("expected subscript load through deref");
        };
        let ValExprKind::PtrStep { ptr: decay, elem_size: 4, .. } = &step.kind else {
            panic!("expected pointer step with int stride");
        };
        let ValExprKind::ArrayDecay(Place::Deref(call)) = &decay.kind else {
            panic!("expected explicit array decay");
        };
        let ValExprKind::Call { callee, .. } = &call.kind else {
            panic!("expected call");
        };
        assert_eq!(*callee, f_id);
    }

    #[test]
    fn self_initializer_resolves_to_inner_decl_per_6_2_1_p7() {
        let program = analyze(
            "int main(void) {
                 int x = 1;
                 {
                     int x = x;
                 }
                 return x;
             }",
        )
        .unwrap();

        let body = &program.funcs[0].body;
        let checked::StmtKind::Decls(outer_decls) = &body[0].kind else {
            panic!("expected outer decl");
        };
        let outer_x = outer_decls[0].decl;

        let checked::StmtKind::Compound(inner_stmts) = &body[1].kind else {
            panic!("expected inner block");
        };
        let checked::StmtKind::Decls(inner_decls) = &inner_stmts[0].kind else {
            panic!("expected inner decl");
        };
        let inner_x = inner_decls[0].decl;
        assert_ne!(outer_x, inner_x);

        let LocalKind::Scalar { init: Some(init), .. } = &inner_decls[0].kind else {
            panic!("expected scalar initializer");
        };
        let ValExprKind::Load(Place::Local(init_ref)) = &init.kind else {
            panic!("expected local load in initializer");
        };
        assert_eq!(*init_ref, inner_x);

        let checked::StmtKind::Return(Some(ret_expr)) = &body[2].kind else {
            panic!("expected return");
        };
        let ValExprKind::Load(Place::Local(ret_ref)) = &ret_expr.kind else {
            panic!("expected local load in return");
        };
        assert_eq!(*ret_ref, outer_x);
        assert_eq!(program.info.decls[outer_x].name.as_deref(), Some("x"));
        assert_eq!(program.info.decls[inner_x].name.as_deref(), Some("x"));
    }

    #[test]
    fn unnamed_parameter_has_distinct_decl_id_and_no_name() {
        let program = analyze("int f(int, int x) { return x; }").unwrap();
        let f_def = &program.funcs[0];
        let f_id = f_def.id;
        let p0 = f_def.params[0].decl;
        let p1 = f_def.params[1].decl;
        assert_ne!(p0, p1);
        assert_eq!(program.info.decls[p0].name, None);
        assert_eq!(program.info.decls[p1].name.as_deref(), Some("x"));
        assert_eq!(
            program.info.decls[p0].kind,
            DeclKind::Param { func: f_id, index: 0, ty: CType::INT }
        );
        assert_eq!(
            program.info.decls[p1].kind,
            DeclKind::Param { func: f_id, index: 1, ty: CType::INT }
        );

        let checked::StmtKind::Return(Some(ret_expr)) = &f_def.body[0].kind else {
            panic!("expected return");
        };
        let ValExprKind::Load(Place::Local(id)) = &ret_expr.kind else {
            panic!("expected local load");
        };
        assert_eq!(*id, p1);
    }

    #[test]
    fn labels_and_ordinary_identifiers_occupy_separate_namespaces() {
        let program = analyze(
            "int f(int f) {
                 goto f;
             f:
                 return f;
             }",
        )
        .unwrap();

        let f_def = &program.funcs[0];
        let f_id = f_def.id;
        let param_id = f_def.params[0].decl;
        let checked::StmtKind::Goto(goto_id) = &f_def.body[0].kind else {
            panic!("expected goto");
        };
        let checked::StmtKind::Label { kind: LabelKind::Named(label_id), .. } = &f_def.body[1].kind
        else {
            panic!("expected label");
        };
        assert_eq!(goto_id, label_id);
        assert_eq!(program.info.labels[*label_id].name, "f");
        assert_eq!(program.info.labels[*label_id].func, f_id);

        let checked::StmtKind::Return(Some(ret_expr)) = &f_def.body[2].kind else {
            panic!("expected return");
        };
        let ValExprKind::Load(Place::Local(id)) = &ret_expr.kind else {
            panic!("expected local load");
        };
        assert_eq!(*id, param_id);
        assert_ne!(param_id, program.info.funcs[f_id].decl);
    }

    #[test]
    fn undefined_and_duplicate_labels_are_diagnosed() {
        let err = analyze("int main(void) { goto missing; }").unwrap_err();
        assert_eq!(err.to_string(), "use of undeclared label `missing`");

        let err = analyze("int main(void) { L: L: return 0; }").unwrap_err();
        assert_eq!(err.to_string(), "redefinition of label `L`");
    }

    #[test]
    fn checked_operators_and_updates_resolve_signedness_conversions_and_strides() {
        let program = analyze(
            "int f(unsigned int u, short *p, short s) {
                 unsigned int q = u / 3;
                 s += 1;
                 p++;
                 return q < 10u;
             }",
        )
        .unwrap();

        let body = &program.funcs[0].body;
        // `u / 3`: resolved to UDiv in UInt with rhs converted to UInt.
        let checked::StmtKind::Decls(decls) = &body[0].kind else {
            panic!("expected decl");
        };
        let LocalKind::Scalar { init: Some(div), .. } = &decls[0].kind else {
            panic!("expected init");
        };
        assert!(matches!(
            div.kind,
            ValExprKind::IntBin { op: IBinOp::UDiv, ty: IntTy::UInt, .. }
        ));

        // `s += 1`: unified Update with explicit narrowing back to Short.
        let checked::StmtKind::Expr(VoidExpr { kind: VoidExprKind::Discard(upd), .. }) =
            &body[1].kind
        else {
            panic!("expected discarded update");
        };
        let ValExprKind::Update {
            op:
                UpdateOp::Int {
                    op: IBinOp::Add,
                    comp_ty: IntTy::Int,
                    to_comp: Conv::Keep,
                    to_place,
                    ..
                },
            yield_old: false,
            ..
        } = &upd.kind
        else {
            panic!("expected integer update");
        };
        assert_eq!(*to_place, Conv::Wrap(CastKind::Sext16));

        // `p++`: unified Update with pointer stride 2 (sizeof(short)) and yield_old = true.
        let checked::StmtKind::Expr(VoidExpr { kind: VoidExprKind::Discard(inc), .. }) =
            &body[2].kind
        else {
            panic!("expected discarded inc");
        };
        assert!(matches!(
            inc.kind,
            ValExprKind::Update {
                op: UpdateOp::PtrStep { dir: PtrStepDir::Add, elem_size: 2, .. },
                yield_old: true,
                ..
            }
        ));

        // `q < 10u`: unsigned comparison predicate ULt.
        let checked::StmtKind::Return(Some(cmp)) = &body[3].kind else {
            panic!("expected return");
        };
        assert!(matches!(
            cmp.kind,
            ValExprKind::Cmp { pred: IPred::ULt, operand_ty: ScalarTy::Int(IntTy::UInt), .. }
        ));
    }

    #[test]
    fn addr_of_and_array_decay_remain_distinct_on_array_places() {
        let program = analyze(
            "int main(void) {
                 int a[3];
                 int *p = a;
                 int (*q)[3] = &a;
                 return p == *q;
             }",
        )
        .unwrap();

        let body = &program.funcs[0].body;
        let checked::StmtKind::Decls(p_decl) = &body[1].kind else {
            panic!("expected p decl");
        };
        let LocalKind::Scalar { init: Some(p_init), .. } = &p_decl[0].kind else {
            panic!("expected p init");
        };
        assert!(matches!(
            p_init.kind,
            ValExprKind::ArrayDecay(Place::Local(_))
        ));

        let checked::StmtKind::Decls(q_decl) = &body[2].kind else {
            panic!("expected q decl");
        };
        let LocalKind::Scalar { init: Some(q_init), .. } = &q_decl[0].kind else {
            panic!("expected q init");
        };
        assert!(matches!(q_init.kind, ValExprKind::AddrOf(Place::Local(_))));
    }

    #[test]
    fn void_expressions_and_folded_case_labels_use_dedicated_checked_forms() {
        let program = analyze(
            "void noop(void) {}
             int main(void) {
                 int x = 0;
                 void *v = &x;
                 *v;
                 (void)noop();
                 void *p = &*v;
                 switch ((short)x) {
                     case 4294967296L + 5: return p != 0;
                 }
                 return 0;
             }",
        )
        .unwrap();

        let body = &program.funcs[1].body;
        // `*v;` evaluates only the pointer and discards it.
        assert!(matches!(
            body[2].kind,
            checked::StmtKind::Expr(VoidExpr {
                kind: VoidExprKind::Discard(ValExpr {
                    kind: ValExprKind::Load(Place::Local(_)),
                    ..
                }),
                ..
            })
        ));
        // `(void)noop();` wraps a `VoidExprKind::Call` in `VoidExprKind::Cast`.
        assert!(matches!(
            body[3].kind,
            checked::StmtKind::Expr(VoidExpr {
                kind: VoidExprKind::Cast(ref inner),
                ..
            }) if matches!(inner.kind, VoidExprKind::Call { .. })
        ));
        // `&*v` keeps `AddrOf(Place::Deref(_))` without a load.
        let checked::StmtKind::Decls(p_decl) = &body[4].kind else {
            panic!("expected p decl");
        };
        let LocalKind::Scalar { init: Some(p_init), .. } = &p_decl[0].kind else {
            panic!("expected p init");
        };
        assert!(matches!(p_init.kind, ValExprKind::AddrOf(Place::Deref(_))));

        // Switch discriminant is promoted to `Int` and the case label is pre-folded to 5.
        let checked::StmtKind::Switch { disc_ty: IntTy::Int, body: sw_body, .. } = &body[5].kind
        else {
            panic!("expected promoted int switch");
        };
        let checked::StmtKind::Compound(sw_stmts) = &sw_body.kind else {
            panic!("expected switch block");
        };
        assert!(matches!(
            sw_stmts[0].kind,
            checked::StmtKind::Label { kind: LabelKind::Case(5), .. }
        ));
    }

    #[test]
    fn unary_plus_promotes_narrow_integers_and_preserves_wider_types() {
        let program = analyze(
            "int main(void) {
                 char c = 1;
                 unsigned char uc = 2;
                 short s = 3;
                 unsigned short us = 4;
                 bool b = true;
                 unsigned int u = 5u;
                 long l = 6L;
                 +c;
                 +uc;
                 +s;
                 +us;
                 +b;
                 +u;
                 +l;
                 return 0;
             }",
        )
        .unwrap();

        let body = &program.funcs[0].body;
        let expected = [
            (7, IntTy::Int, true),
            (8, IntTy::Int, true),
            (9, IntTy::Int, true),
            (10, IntTy::Int, true),
            (11, IntTy::Int, true),
            (12, IntTy::UInt, false),
            (13, IntTy::Long, false),
        ];
        for (idx, ty, converted) in expected {
            let checked::StmtKind::Expr(VoidExpr { kind: VoidExprKind::Discard(expr), .. }) =
                &body[idx].kind
            else {
                panic!("expected discarded unary plus at stmt {idx}");
            };
            assert_eq!(expr.ty, ScalarTy::Int(ty));
            assert_eq!(
                matches!(expr.kind, ValExprKind::Convert { conv: Conv::Keep, .. }),
                converted
            );
        }
    }

    #[test]
    fn block_scope_function_decls_share_func_id_without_leaking_visibility() {
        let program = analyze(
            "int (*g(void))[];
             void f(void) {
                 int (*g(void))[3];
                 int (*p)[3] = g();
                 (void)p;
             }
             int main(void) {
                 int (*q)[4] = g();
                 return q != 0;
             }
             int (*g(void))[] { return 0; }",
        )
        .unwrap();

        assert_eq!(program.info.funcs.len(), 3);
        let g_id = program
            .info
            .funcs
            .iter()
            .find_map(|(id, sig)| (sig.name == "g").then_some(id))
            .unwrap();
        assert!(program.info.funcs[g_id].defined);

        // Both calls (inside `f` via block-scope decl and inside `main` via
        // file-scope decl) resolve to the same `FuncId`.
        let f_body = &program.funcs[0].body;
        let checked::StmtKind::Decls(p_decl) = &f_body[1].kind else {
            panic!("expected p decl");
        };
        let LocalKind::Scalar { init: Some(p_init), .. } = &p_decl[0].kind else {
            panic!("expected p init");
        };
        assert!(matches!(p_init.kind, ValExprKind::Call { callee, .. } if callee == g_id));

        let main_body = &program.funcs[1].body;
        let checked::StmtKind::Decls(q_decl) = &main_body[0].kind else {
            panic!("expected q decl");
        };
        let LocalKind::Scalar { init: Some(q_init), .. } = &q_decl[0].kind else {
            panic!("expected q init");
        };
        assert!(matches!(q_init.kind, ValExprKind::Call { callee, .. } if callee == g_id));

        // Out-of-scope block declaration is not visible after its block closes.
        let err = analyze("int main(void) { { int h(void); } return h(); }").unwrap_err();
        assert_eq!(err.to_string(), "call to undeclared function `h`");

        // Incompatible declarations across disjoint blocks still conflict (6.2.7p2).
        let err = analyze(
            "void a(void) { int (*h(void))[3]; }
             void b(void) { int (*h(void))[4]; }",
        )
        .unwrap_err();
        assert_eq!(err.to_string(), "conflicting declaration of `h`");
    }

    #[test]
    fn definition_uses_composite_return_and_keeps_own_param_types() {
        let program = analyze(
            "int (*f(int (*p)[4]))[3];
             int (*f(int (*p)[]))[] {
                 int (*q)[5] = p;
                 (void)q;
                 return 0;
             }",
        )
        .unwrap();

        let f_def = &program.funcs[0];
        let p_decl = f_def.params[0].decl;
        // Parameter keeps its own declared `int (*)[]` (no linkage, 6.2.2p6).
        assert_eq!(
            program.info.decls[p_decl].object_ty(),
            Some(&CType::Ptr(Box::new(CType::Array(
                Box::new(CType::INT),
                None
            ))))
        );
        // Function entity carries the composite `int (*)[3]` return and `int (*)[4]` param.
        let arr3 = CType::Ptr(Box::new(CType::Array(Box::new(CType::INT), Some(3))));
        let arr4 = CType::Ptr(Box::new(CType::Array(Box::new(CType::INT), Some(4))));
        assert_eq!(program.info.funcs[f_def.id].ty.ret, arr3);
        assert_eq!(program.info.funcs[f_def.id].ty.params, vec![arr4]);

        // Returning `int (*)[4]` violates the composite `int (*)[3]` return type.
        let err = analyze(
            "int (*f(void))[3];
             int (*f(void))[] { int a[4]; return &a; }",
        )
        .unwrap_err();
        assert!(err.to_string().contains("incompatible"));

        // Recursive call uses the composite `int (*)[4]` parameter type.
        let err = analyze(
            "int (*f(int (*p)[4]))[3];
             int (*f(int (*p)[]))[] { int a[3]; return f(&a); }",
        )
        .unwrap_err();
        assert!(err.to_string().contains("incompatible"));
    }
}
