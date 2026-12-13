use std::collections::{HashMap, HashSet};

use anyhow::anyhow;

use crate::ast::{
    ArrayDim, BinOp, CType, DeclaredType, Derived, Expr, ExprKind, ExtDecl, ExtDeclKind, FuncTy,
    InitDeclarator, IntTy, LabelKind, MAX_OBJECT_SIZE, Name, PTRDIFF, Param, Stmt, StmtKind,
    TranslationUnit, UnOp,
};
use crate::diagnostic::{Error, Span};
use crate::types::{DeclId, FuncId, IdTable, LabelId};

type Result<T> = std::result::Result<T, Error>;

/// A file-scope function entity (N3220 6.2.7p4), indexed by `FuncId`.
/// Compatible redeclarations denote one entity whose `ty` is the composite of
/// the declarations seen so far.
#[derive(Debug)]
pub struct FuncSig {
    pub decl: DeclId,
    pub name: String,
    pub ty: FuncTy,
    pub defined: bool,
    pub span: Span,
}

/// Category of an ordinary-namespace declaration (N3220 6.2.3). Separating
/// storage-bearing objects from functions (and later globals, static locals,
/// typedefs, and enum constants) prevents non-storage symbols from being
/// treated as local slots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeclKind {
    Func(FuncId),
    Param { func: FuncId, index: usize, ty: CType },
    ProtoParam { ty: CType },
    Local { func: FuncId, ty: CType },
}

/// One ordinary-namespace declaration (N3220 6.2.3), indexed by `DeclId`.
/// Function types live exclusively in `FuncSig` so composite updates have one
/// owner.
#[derive(Debug)]
pub struct DeclInfo {
    pub name: Option<String>,
    pub kind: DeclKind,
    pub span: Span,
}

impl DeclInfo {
    /// Declared type of a storage-bearing object (`Param` or `Local`), or
    /// `None` for non-storage symbols (functions and prototype-only parameters).
    pub fn object_ty(&self) -> Option<&CType> {
        match &self.kind {
            DeclKind::Param { ty, .. } | DeclKind::Local { ty, .. } => Some(ty),
            DeclKind::Func(_) | DeclKind::ProtoParam { .. } => None,
        }
    }
}

/// A function-scoped `goto` label (N3220 6.2.1p3, 6.2.3), indexed by
/// `LabelId`. Only defined labels enter this table.
#[derive(Debug)]
pub struct LabelInfo {
    pub name: String,
    pub func: FuncId,
    pub span: Span,
}

/// The resolved symbol tables sema hands to HIR generation: all ordinary
/// declarations, function entities, and labels indexed by namespace-typed ids.
#[derive(Debug, Default)]
pub struct ProgramInfo {
    pub decls: IdTable<DeclId, DeclInfo>,
    pub funcs: IdTable<FuncId, FuncSig>,
    pub labels: IdTable<LabelId, LabelInfo>,
}

impl ProgramInfo {
    fn insert_func(
        &mut self,
        name: String,
        ty: FuncTy,
        defined: bool,
        span: Span,
    ) -> (DeclId, FuncId) {
        let func_id = self.funcs.next_id();
        let decl_id = self.decls.push(DeclInfo {
            name: Some(name.clone()),
            kind: DeclKind::Func(func_id),
            span: span.clone(),
        });
        let pushed = self
            .funcs
            .push(FuncSig { decl: decl_id, name, ty, defined, span });
        debug_assert_eq!(pushed, func_id);
        (decl_id, func_id)
    }

    pub fn object_ty(&self, id: DeclId) -> &CType {
        self.decls[id]
            .object_ty()
            .expect("declaration is not an object")
    }
}

// Lexical scope stack for C's ordinary identifier name space (N3220 6.2.3):
// scope 0 is file scope and persists across the translation unit; prototype,
// function-body, block, and `for`-clause scopes nest above it (6.2.1).
struct OrdinaryScopes {
    scopes: Vec<HashMap<String, DeclId>>,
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

    fn lookup(&self, name: &str) -> Option<DeclId> {
        self.scopes.iter().rev().find_map(|s| s.get(name).copied())
    }

    fn lookup_current(&self, name: &str) -> Option<DeclId> {
        self.scopes.last().unwrap().get(name).copied()
    }

    fn lookup_file(&self, name: &str) -> Option<DeclId> {
        self.scopes[0].get(name).copied()
    }

    fn bind(&mut self, name: String, id: DeclId) {
        let prev = self.scopes.last_mut().unwrap().insert(name, id);
        debug_assert!(
            prev.is_none(),
            "caller checks for same-scope conflicts before binding"
        );
    }

    fn bind_file(&mut self, name: String, id: DeclId) {
        let prev = self.scopes[0].insert(name, id);
        debug_assert!(prev.is_none(), "caller checks file scope before binding");
    }
}

pub struct Sema {
    info: ProgramInfo,
    scopes: OrdinaryScopes,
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
            loop_depth: 0,
            switches: Vec::new(),
            labels: HashMap::new(),
        }
    }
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

    // N3220 6.2.7p4: each body sees the composite of declarations visible
    // at that point, not declarations later in the translation unit.
    pub fn analyze(mut self, unit: &mut TranslationUnit) -> Result<ProgramInfo> {
        for decl in &mut unit.decls {
            let func_id = self.collect(decl)?;
            if let ExtDeclKind::FuncDef { ret, params, body, .. } = &mut decl.kind {
                let ret = ret.clone();
                self.check_func_body(func_id, &ret, params, body)?;
            }
        }
        Ok(self.info)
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
        params: &[Param],
        body: &mut Stmt,
    ) -> Result<()> {
        // Parameters share the body's outermost scope (6.2.1p4), so its items
        // are checked in this scope rather than entering another.
        self.in_scope(|this| {
            this.bind_def_params(func, params);
            this.loop_depth = 0;
            this.labels.clear();
            this.collect_labels(body, func)?;
            let StmtKind::Compound(stmts) = &mut body.kind else {
                unreachable!("a function body is a compound statement");
            };
            for stmt in stmts {
                this.check_stmt(stmt, func, ret)?;
            }
            Ok(())
        })
    }

    // ----- signature collection ------------------------------------

    fn collect(&mut self, decl: &mut ExtDecl) -> Result<FuncId> {
        let (ret, ret_derived, ident, params, varargs, defined) = match &mut decl.kind {
            ExtDeclKind::FuncDef { ret, ret_derived, ident, params, varargs, .. } => {
                (ret, ret_derived, ident, params, *varargs, true)
            }
            ExtDeclKind::FuncDecl { ret, ret_derived, ident, params, varargs } => {
                (ret, ret_derived, ident, params, *varargs, false)
            }
        };

        (*ret, _) = self.resolve(ret.clone(), ret_derived)?;
        if matches!(ret, CType::Array(..)) {
            let name = ident.parsed();
            return Err(decl.span.clone().into_error(anyhow!(
                "`{name}` declared as a function returning an array"
            )));
        }
        let ty = self.func_of(ret.clone(), params, varargs, &decl.span)?;
        check_function_pointer(ret, &decl.span)?;
        if ret != &CType::Void && !supported_scalar(ret) {
            return Err(decl
                .span
                .clone()
                .into_error(anyhow!("`{ret}` functions are not yet supported (TBD)")));
        }

        let name = ident.parsed();
        let func_id = match self.scopes.lookup_file(name) {
            None => {
                let (decl_id, func_id) =
                    self.info
                        .insert_func(name.to_string(), ty, defined, decl.span.clone());
                let owned = ident.resolve(func_id);
                self.scopes.bind_file(owned, decl_id);
                func_id
            }
            Some(decl_id) => {
                let DeclKind::Func(func_id) = self.info.decls[decl_id].kind else {
                    return Err(decl
                        .span
                        .clone()
                        .into_error(anyhow!("conflicting declaration of `{name}`")));
                };
                let prev = &mut self.info.funcs[func_id];
                let Some(composite) = prev.ty.composite(&ty) else {
                    return Err(decl
                        .span
                        .clone()
                        .into_error(anyhow!("conflicting declaration of `{name}`")));
                };
                // The function's type becomes the composite (6.2.7p4); this
                // declaration's own return and parameter types stay as
                // declared, so a body can't step over a bound only an
                // earlier prototype knew.
                prev.ty = composite;
                if defined {
                    if prev.defined {
                        return Err(decl
                            .span
                            .clone()
                            .into_error(anyhow!("redefinition of `{name}`")));
                    }
                    prev.defined = true;
                }
                ident.resolve(func_id);
                func_id
            }
        };
        Ok(func_id)
    }

    // ----- type annotation + subset legality -----------------------

    // Promote the definition's parameter declarations into body-owned
    // parameters and bind named ones in the outermost scope (6.2.1p4, 6.9.1p6).
    fn bind_def_params(&mut self, func: FuncId, params: &[Param]) {
        for (index, p) in params.iter().enumerate() {
            let id = p.name.resolved();
            let decl = &mut self.info.decls[id];
            let DeclKind::ProtoParam { ty } = &decl.kind else {
                unreachable!("func_of allocates prototype parameter declarations");
            };
            decl.kind = DeclKind::Param { func, index, ty: ty.clone() };
            if let Some(name) = decl.name.clone() {
                self.scopes.bind(name, id);
            }
        }
    }

    // N3220 6.7.6: construction is independent of the declaration's context.
    // Completeness is explicit so objects and elements can impose their own
    // constraints while pointers can name incomplete types.
    fn resolve(&mut self, mut ty: CType, derived: &mut Vec<Derived>) -> Result<(CType, bool)> {
        for d in derived.iter_mut().rev() {
            ty = match d {
                Derived::Ptr => CType::Ptr(Box::new(ty)),
                Derived::Array(dim) => self.array_of(ty, dim)?,
                Derived::Func { params, varargs, span } => {
                    CType::Func(Box::new(self.func_of(ty, params, *varargs, span)?))
                }
            };
        }
        derived.clear();
        let complete = ty.layout().is_some();
        Ok((ty, complete))
    }

    fn array_of(&mut self, elem: CType, dim: &mut ArrayDim) -> Result<CType> {
        let err = |msg: &str| dim.span.clone().into_error(anyhow!("{msg}"));
        if elem == CType::Void {
            return Err(err("declaration of an array of `void`"));
        }
        let Some(layout) = elem.layout() else {
            return Err(err("array type has incomplete element type"));
        };
        let n = self.array_size(dim)?;
        if let Some(n) = n {
            if !layout
                .size
                .checked_mul(n)
                .is_some_and(|s| s <= MAX_OBJECT_SIZE)
            {
                return Err(dim
                    .span
                    .clone()
                    .into_error(anyhow!("size of array is too large")));
            }
        }
        Ok(CType::Array(Box::new(elem), n))
    }

    fn func_of(
        &mut self,
        ret: CType,
        params: &mut [Param],
        varargs: bool,
        span: &Span,
    ) -> Result<FuncTy> {
        if matches!(ret, CType::Array(..) | CType::Func(_)) {
            return Err(span
                .clone()
                .into_error(anyhow!("function returning an array or function")));
        }
        self.in_scope(|this| {
            for p in params.iter_mut() {
                let (ty, _) = this.resolve(p.ty.clone(), &mut p.derived)?;
                p.ty = match ty {
                    CType::Array(elem, _) => CType::Ptr(elem),
                    CType::Func(_) => CType::Ptr(Box::new(ty)),
                    _ => ty,
                };
                if p.ty == CType::Void {
                    return Err(p
                        .span
                        .clone()
                        .into_error(anyhow!("parameter has `void` type")));
                }
                check_function_pointer(&p.ty, &p.span)?;
                if !supported_scalar(&p.ty) {
                    return Err(p
                        .span
                        .clone()
                        .into_error(anyhow!("`{}` parameters are not yet supported (TBD)", p.ty)));
                }
                // One prototype scope per parameter list (6.2.1p4), where a
                // name is declared once (6.7p3). Unnamed parameters still
                // receive an identity and argument slot (6.9.1p6).
                if let Some(name) = p.name.parsed()
                    && this.scopes.lookup_current(name).is_some()
                {
                    return Err(p
                        .span
                        .clone()
                        .into_error(anyhow!("redeclaration of parameter `{name}`")));
                }
                let decl_id = this.info.decls.push(DeclInfo {
                    name: p.name.parsed().map(str::to_string),
                    kind: DeclKind::ProtoParam { ty: p.ty.clone() },
                    span: p.span.clone(),
                });
                if let Some(name) = p.name.resolve(decl_id) {
                    this.scopes.bind(name, decl_id);
                }
            }
            Ok(FuncTy {
                ret,
                params: params.iter().map(|p| p.ty.clone()).collect(),
                varargs,
            })
        })
    }

    // N3220 6.7.6.2: an omitted bound is incomplete, not a zero bound.
    fn array_size(&mut self, dim: &mut ArrayDim) -> Result<Option<u64>> {
        let Some(size) = &mut dim.size else {
            return Ok(None);
        };
        self.check_expr(size)?;
        let err = |msg: &str| size.span.clone().into_error(anyhow!("{msg}"));
        let sty = size.ty.clone().expect("just annotated");
        let Some(ity) = sty.int() else {
            return Err(err(&format!("size of array has non-integer type `{sty}`")));
        };
        match const_eval_int(size)? {
            Some(n) if ity.is_signed() && n < 0 => Err(err("size of array is negative")),
            Some(0) => Err(err("zero-length arrays are not yet supported (TBD)")),
            // canonical, so an unsigned size reads back as `u64`
            Some(n) => Ok(Some(n as u64)),
            None => Err(err("array size is not an integer constant expression \
                 (variable-length arrays are TBD)")),
        }
    }

    /// Gather every named label in a function body (function scope, not block
    /// scope — 6.2.1p3), assigning each its `LabelId` and diagnosing
    /// redefinitions. Run before the body walk so forward `goto`s resolve.
    fn collect_labels(&mut self, stmt: &mut Stmt, func: FuncId) -> Result<()> {
        match &mut stmt.kind {
            StmtKind::Label { kind, body } => {
                if let LabelKind::Named(label) = kind {
                    let name = label.parsed();
                    if self.labels.contains_key(name) {
                        return Err(stmt
                            .span
                            .clone()
                            .into_error(anyhow!("redefinition of label `{name}`")));
                    }
                    let id = self.info.labels.push(LabelInfo {
                        name: name.to_string(),
                        func,
                        span: stmt.span.clone(),
                    });
                    let owned = label.resolve(id);
                    self.labels.insert(owned, id);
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

    fn declare_local(
        &mut self,
        func: FuncId,
        specifiers: &CType,
        item: &mut InitDeclarator,
    ) -> Result<()> {
        let DeclaredType::Parsed(derived) = &mut item.ty else {
            unreachable!("declaration checked once")
        };
        let (resolved, complete) = self.resolve(specifiers.clone(), derived)?;
        let name = item.name.parsed();
        let ty = &resolved;
        check_function_pointer(ty, &item.span)?;
        if !complete && matches!(ty, CType::Array(..)) {
            return Err(item
                .span
                .clone()
                .into_error(anyhow!("array size missing in `{name}`")));
        }
        // an object needs a complete type (6.7p7); `void` never is
        if *ty == CType::Void {
            return Err(item
                .span
                .clone()
                .into_error(anyhow!("variable `{name}` declared `void`")));
        }
        // Current subset: the integer family, pointers, and arrays.
        if !supported_object(ty) {
            return Err(item
                .span
                .clone()
                .into_error(anyhow!("`{ty}` locals are not yet supported (TBD)")));
        }
        if matches!(ty, CType::Array(..)) && item.init.is_some() {
            return Err(item
                .span
                .clone()
                .into_error(anyhow!("array initializers are not yet supported (TBD)")));
        }
        if self.scopes.lookup_current(name).is_some() {
            return Err(item
                .span
                .clone()
                .into_error(anyhow!("redeclaration of `{name}`")));
        }
        // The name enters scope after its declarator and before its initializer
        // (6.2.1p7), so `int x = x;` resolves to this declaration.
        let decl_id = self.info.decls.push(DeclInfo {
            name: Some(name.to_string()),
            kind: DeclKind::Local { func, ty: resolved.clone() },
            span: item.span.clone(),
        });
        let owned = item.name.resolve(decl_id);
        self.scopes.bind(owned, decl_id);
        if let Some(init) = &mut item.init {
            self.check_expr(init)?;
            // initialization converts as assignment does (6.7.10p12)
            check_assign(ty, init)?;
            convert(init, ty);
        }
        item.ty = DeclaredType::Resolved(resolved);
        Ok(())
    }

    fn check_label(&mut self, kind: &mut LabelKind, span: &Span) -> Result<()> {
        match kind {
            LabelKind::Case(value) => {
                if self.switches.is_empty() {
                    return Err(span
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
                Ok(())
            }
            LabelKind::Default => {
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
                Ok(())
            }
            LabelKind::Named(_) => Ok(()),
        }
    }

    fn check_stmt(&mut self, stmt: &mut Stmt, func: FuncId, ret: &CType) -> Result<()> {
        match &mut stmt.kind {
            StmtKind::Compound(stmts) => {
                // a block opens a scope; its declarations vanish at the `}`
                self.in_scope(|this| {
                    for s in stmts {
                        this.check_stmt(s, func, ret)?;
                    }
                    Ok(())
                })
            }
            StmtKind::Decl(decl) => {
                for item in &mut decl.declarators {
                    self.declare_local(func, &decl.specifiers, item)?;
                }
                Ok(())
            }
            StmtKind::Expr(expr) => self.check_maybe_void(expr),
            StmtKind::If { cond, then, els } => {
                self.check_expr(cond)?;
                self.check_stmt(then, func, ret)?;
                if let Some(els) = els {
                    self.check_stmt(els, func, ret)?;
                }
                Ok(())
            }
            StmtKind::While { cond, body } => {
                self.check_expr(cond)?;
                self.loop_depth += 1;
                self.check_stmt(body, func, ret)?;
                self.loop_depth -= 1;
                Ok(())
            }
            StmtKind::DoWhile { body, cond } => {
                // Body first (it always runs once), then the controlling
                // expression, which lives in the enclosing scope.
                self.loop_depth += 1;
                self.check_stmt(body, func, ret)?;
                self.loop_depth -= 1;
                self.check_expr(cond)?;
                Ok(())
            }
            StmtKind::For { init, cond, step, body } => {
                // The for clause opens a scope enclosing cond, step, and body
                // (6.8.5.3); the body's own block still nests inside it.
                self.in_scope(|this| {
                    if let Some(init) = init {
                        this.check_stmt(init, func, ret)?;
                    }
                    if let Some(cond) = cond {
                        this.check_expr(cond)?;
                    }
                    if let Some(step) = step {
                        this.check_maybe_void(step)?;
                    }
                    this.loop_depth += 1;
                    let res = this.check_stmt(body, func, ret);
                    this.loop_depth -= 1;
                    res
                })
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
                let res = self.check_stmt(body, func, ret);
                self.switches.pop();
                res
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
                let name = label.parsed();
                let Some(&id) = self.labels.get(name) else {
                    return Err(stmt
                        .span
                        .clone()
                        .into_error(anyhow!("use of undeclared label `{name}`")));
                };
                label.resolve(id);
                Ok(())
            }
            StmtKind::Label { kind, body } => {
                self.check_label(kind, &stmt.span)?;
                if let Some(body) = body {
                    self.check_stmt(body, func, ret)?;
                }
                Ok(())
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
    fn check_expr(&mut self, expr: &mut Expr) -> Result<()> {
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
    fn check_maybe_void(&mut self, expr: &mut Expr) -> Result<()> {
        self.check_object(expr)?;
        if let Some(ty @ CType::Array(..)) = &expr.ty {
            let ptr = ty.decay();
            convert(expr, &ptr);
        }
        Ok(())
    }

    fn check_ident(&self, name: &mut Name<DeclId>, span: &Span) -> Result<CType> {
        let ident = name.parsed();
        let Some(decl_id) = self.scopes.lookup(ident) else {
            return Err(span
                .clone()
                .into_error(anyhow!("use of undeclared identifier `{ident}`")));
        };
        match &self.info.decls[decl_id].kind {
            DeclKind::Func(_) => Err(span
                .clone()
                .into_error(anyhow!("function designators are not yet supported (TBD)"))),
            DeclKind::Param { ty, .. }
            | DeclKind::ProtoParam { ty }
            | DeclKind::Local { ty, .. } => {
                let ty = ty.clone();
                name.resolve(decl_id);
                Ok(ty)
            }
        }
    }

    fn check_call(
        &mut self,
        callee: &mut Name<FuncId>,
        args: &mut [Expr],
        span: &Span,
    ) -> Result<CType> {
        let name = callee.parsed();
        let func_id = match self.scopes.lookup(name) {
            Some(decl_id) => match self.info.decls[decl_id].kind {
                DeclKind::Func(func_id) => func_id,
                _ => {
                    return Err(span
                        .clone()
                        .into_error(anyhow!("called object `{name}` is not a function")));
                }
            },
            None => {
                return Err(span
                    .clone()
                    .into_error(anyhow!("call to undeclared function `{name}`")));
            }
        };
        // Arity: exact for a prototyped function; a variadic tail (once it
        // exists) only relaxes the upper bound.
        let sig = &self.info.funcs[func_id];
        let (param_tys, varargs, ret) = (sig.ty.params.clone(), sig.ty.varargs, sig.ty.ret.clone());
        if args.len() < param_tys.len() || (!varargs && args.len() > param_tys.len()) {
            return Err(span.clone().into_error(anyhow!(
                "`{name}` takes {} argument(s), but {} given",
                param_tys.len(),
                args.len()
            )));
        }
        callee.resolve(func_id);
        for (arg, pty) in args.iter_mut().zip(&param_tys) {
            self.check_expr(arg)?;
            // each argument converts to its parameter's type as if by
            // assignment (6.5.2.2p4), so the same constraint applies
            check_assign(pty, arg)?;
            convert(arg, pty);
        }
        Ok(ret)
    }

    /// Compute and store an expression's type, and make each implicit
    /// conversion of its operands an explicit `Convert` node (design.org:
    /// everything implicit is explicit before HIR), so later stages read the
    /// conversions off the tree instead of re-deriving them. An array result
    /// keeps its type: this entry point is for the operand of `&` and the
    /// target of an assignment, which designate the array object itself.
    fn check_object(&mut self, expr: &mut Expr) -> Result<()> {
        let span = expr.span.clone();
        let ty = match &mut expr.kind {
            ExprKind::IntLit { ty, .. } => ty.clone(),
            // an identifier's type and identity come from its declaration
            ExprKind::Ident { name } => self.check_ident(name, &span)?,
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
                    if let Some(common) = t.composite(v) {
                        common
                    } else if t.is_pointer() && is_npc(els) {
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
            ExprKind::Call { callee, args } => self.check_call(callee, args, &span)?,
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
                (*ty, _) = self.resolve(ty.clone(), derived)?;
                if matches!(ty, CType::Func(_)) {
                    return Err(span.into_error(anyhow!("cast specifies function type")));
                }
                check_function_pointer(ty, &span)?;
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
                        BinOp::Eq | BinOp::Ne if l.compatible(&r) => CType::INT,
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
                        BinOp::Lt | BinOp::Gt | BinOp::Le | BinOp::Ge if l.compatible(&r) => {
                            CType::INT
                        }
                        BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Gt | BinOp::Le | BinOp::Ge => {
                            return Err(span.into_error(anyhow!(
                                "comparison of incompatible types `{l}` and `{r}`"
                            )));
                        }
                        BinOp::Add if l.is_pointer() && r.is_integer() => l.clone(),
                        BinOp::Add if l.is_integer() && r.is_pointer() => r.clone(),
                        BinOp::Sub if l.is_pointer() && r.is_integer() => l.clone(),
                        BinOp::Sub if l.is_pointer() && l.compatible(&r) => CType::Int(PTRDIFF),
                        _ => {
                            return Err(span.into_error(anyhow!(
                                "invalid operands to binary `{op}` (`{l}` and `{r}`)"
                            )));
                        }
                    };
                    if matches!(op, BinOp::Add | BinOp::Sub) {
                        check_steppable(&ptr, &span)?;
                        if r.is_pointer() {
                            check_steppable(&r, &span)?;
                        }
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
    if ty.pointee().is_some_and(|p| p.layout().is_none()) {
        return Err(span
            .clone()
            .into_error(anyhow!("arithmetic on pointer to incomplete type")));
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
        (CType::Ptr(_), CType::Ptr(_)) => {
            dst.compatible(sty) || is_void_ptr(dst) || is_void_ptr(sty)
        }
        // a null pointer constant converts to any pointer type (6.3.2.3p3)
        (CType::Ptr(_), _) => is_npc(src),
        // a pointer assigns to `bool` (the `!= 0` test) but no other integer
        (&CType::BOOL, CType::Ptr(_)) => true,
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
/// The value is the 64-bit two's-complement form `Conv` works on: the
/// extension of its type's bits. An evaluation with undefined behavior (signed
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

/// Is `e` of a signed integer type?
fn signed_int(e: &Expr) -> bool {
    e.ty.as_ref()
        .and_then(CType::int)
        .is_some_and(IntTy::is_signed)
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
    // an integer constant expression has integer type (6.6p8)
    let Some(ity) = ty.int() else {
        return Err(NoConst::NotIce);
    };
    let wrap = |v: i64| ity.wrap().apply(v);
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
        if wrap(r as i64) as i128 == r {
            Ok(r as i64)
        } else {
            let msg = format!("integer overflow in constant expression of type `{ty}`");
            ub(msg)
        }
    };
    match &e.kind {
        // the value fits its literal type, so its form is its bits
        ExprKind::IntLit { value, .. } => Ok(*value as i64),
        // a conversion, explicit or implicit, to an integer type is permitted
        // (6.6p8); a non-integer operand doesn't fold
        ExprKind::Cast { expr, .. } | ExprKind::Convert { expr } => {
            let from = expr.ty.as_ref().expect("sema checked it");
            let conv = from.conversion(ty).ok_or(NoConst::NotIce)?;
            Ok(conv.apply(fold(expr, live)?))
        }
        // the operand is already promoted to `ty`
        ExprKind::Unary { op, expr } => {
            let v = fold(expr, live)?;
            match op {
                UnOp::Neg if ity.is_signed() => exact(-(v as i128)),
                UnOp::Neg => Ok(wrap(v.wrapping_neg())),
                UnOp::BitNot => Ok(wrap(!v)),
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
            if (signed_int(rhs) && n < 0) || n as u64 >= u64::from(ity.bits()) {
                return ub(format!("shift count `{n}` is out of range for `{ty}`"));
            }
            match op {
                BinOp::Shl if !ity.is_signed() => Ok(wrap(a << n)),
                BinOp::Shl if a < 0 => ub(format!("left shift of negative value `{a}`")),
                BinOp::Shl => exact((a as i128) << n),
                _ if ity.is_signed() => Ok(a >> n),
                _ => Ok(((a as u64) >> n) as i64),
            }
        }
        ExprKind::Binary { op, lhs, rhs } => {
            // both operands are already converted to their common type, which
            // is also `ty` for the arithmetic and bitwise operators
            let a = fold(lhs, live)?;
            let b = fold(rhs, live)?;
            let signed = signed_int(lhs);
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
                    Ok(wrap(r as i64))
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ast::Parser, diagnostic::SourceManager, lexer::Lexer};

    fn analyze(source: &str) -> Result<(TranslationUnit, ProgramInfo)> {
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
        let mut unit = Parser::new(tokens).parse().unwrap();
        let info = Sema::new().analyze(&mut unit)?;
        Ok((unit, info))
    }

    #[test]
    fn redeclared_function_shares_one_func_and_decl_id() {
        let (unit, info) = analyze(
            "int (*f(int (*p)[3]))[];
             int (*f(int (*p)[]))[3] { return p; }
             int main(void) { int a[3]; a[0] = 7; return (*f(&a))[0]; }",
        )
        .unwrap();

        let ExtDeclKind::FuncDecl { ident: proto_id, params: proto_params, .. } =
            &unit.decls[0].kind
        else {
            panic!("expected prototype");
        };
        let ExtDeclKind::FuncDef { ident: def_id, params: def_params, .. } = &unit.decls[1].kind
        else {
            panic!("expected definition");
        };
        let f_id = proto_id.resolved();
        assert_eq!(f_id, def_id.resolved());
        assert_eq!(info.funcs.len(), 2);

        let sig = &info.funcs[f_id];
        assert!(sig.defined);
        assert_eq!(sig.name, "f");
        assert_eq!(info.decls[sig.decl].kind, DeclKind::Func(f_id));
        let expected_arr_ptr = CType::Ptr(Box::new(CType::Array(Box::new(CType::INT), Some(3))));
        assert_eq!(sig.ty.ret, expected_arr_ptr);
        assert_eq!(sig.ty.params, vec![expected_arr_ptr]);

        // Prototype and definition parameters are distinct declarations; only
        // the definition's parameter carries storage.
        let proto_p = proto_params[0].name.resolved();
        let def_p = def_params[0].name.resolved();
        assert_ne!(proto_p, def_p);
        assert!(matches!(
            info.decls[proto_p].kind,
            DeclKind::ProtoParam { .. }
        ));
        assert!(info.decls[proto_p].object_ty().is_none());
        assert!(matches!(
            info.decls[def_p].kind,
            DeclKind::Param { func, index: 0, .. } if func == f_id
        ));
        assert!(info.decls[def_p].object_ty().is_some());

        // The call inside `main` resolves to that same `FuncId`.
        let ExtDeclKind::FuncDef { body, .. } = &unit.decls[2].kind else {
            panic!("expected main");
        };
        let StmtKind::Compound(stmts) = &body.kind else {
            panic!("expected body");
        };
        let StmtKind::Return(Some(ret_expr)) = &stmts[2].kind else {
            panic!("expected return");
        };
        let ExprKind::Deref { expr: add } = &ret_expr.kind else {
            panic!("expected subscript deref");
        };
        let ExprKind::Binary { lhs: decay, .. } = &add.kind else {
            panic!("expected subscript add");
        };
        let ExprKind::Convert { expr: deref } = &decay.kind else {
            panic!("expected array decay");
        };
        let ExprKind::Deref { expr: call } = &deref.kind else {
            panic!("expected pointer deref");
        };
        let ExprKind::Call { callee, .. } = &call.kind else {
            panic!("expected call");
        };
        assert_eq!(callee.resolved(), f_id);
    }

    #[test]
    fn self_initializer_resolves_to_inner_decl_per_6_2_1_p7() {
        let (unit, info) = analyze(
            "int main(void) {
                 int x = 1;
                 {
                     int x = x;
                 }
                 return x;
             }",
        )
        .unwrap();

        let ExtDeclKind::FuncDef { body, .. } = &unit.decls[0].kind else {
            panic!("expected main");
        };
        let StmtKind::Compound(stmts) = &body.kind else {
            panic!("expected compound");
        };
        let StmtKind::Decl(outer_decl) = &stmts[0].kind else {
            panic!("expected outer decl");
        };
        let outer_x = outer_decl.declarators[0].name.resolved();

        let StmtKind::Compound(inner_stmts) = &stmts[1].kind else {
            panic!("expected inner block");
        };
        let StmtKind::Decl(inner_decl) = &inner_stmts[0].kind else {
            panic!("expected inner decl");
        };
        let inner_x = inner_decl.declarators[0].name.resolved();
        assert_ne!(outer_x, inner_x);

        let init = inner_decl.declarators[0].init.as_ref().unwrap();
        let ExprKind::Ident { name: init_ref } = &init.kind else {
            panic!("expected ident in initializer");
        };
        assert_eq!(init_ref.resolved(), inner_x);

        let StmtKind::Return(Some(ret_expr)) = &stmts[2].kind else {
            panic!("expected return");
        };
        let ExprKind::Ident { name: ret_ref } = &ret_expr.kind else {
            panic!("expected ident in return");
        };
        assert_eq!(ret_ref.resolved(), outer_x);
        assert_eq!(info.decls[outer_x].name.as_deref(), Some("x"));
        assert_eq!(info.decls[inner_x].name.as_deref(), Some("x"));
    }

    #[test]
    fn unnamed_parameter_has_distinct_decl_id_and_no_name() {
        let (unit, info) = analyze("int f(int, int x) { return x; }").unwrap();
        let ExtDeclKind::FuncDef { ident, params, body, .. } = &unit.decls[0].kind else {
            panic!("expected def");
        };
        let f_id = ident.resolved();
        let p0 = params[0].name.resolved();
        let p1 = params[1].name.resolved();
        assert_ne!(p0, p1);
        assert_eq!(info.decls[p0].name, None);
        assert_eq!(info.decls[p1].name.as_deref(), Some("x"));
        assert_eq!(
            info.decls[p0].kind,
            DeclKind::Param { func: f_id, index: 0, ty: CType::INT }
        );
        assert_eq!(
            info.decls[p1].kind,
            DeclKind::Param { func: f_id, index: 1, ty: CType::INT }
        );

        let StmtKind::Compound(stmts) = &body.kind else {
            panic!("expected compound");
        };
        let StmtKind::Return(Some(ret_expr)) = &stmts[0].kind else {
            panic!("expected return");
        };
        let ExprKind::Ident { name } = &ret_expr.kind else {
            panic!("expected ident");
        };
        assert_eq!(name.resolved(), p1);
    }

    #[test]
    fn labels_and_ordinary_identifiers_occupy_separate_namespaces() {
        let (unit, info) = analyze(
            "int f(int f) {
                 goto f;
             f:
                 return f;
             }",
        )
        .unwrap();

        let ExtDeclKind::FuncDef { ident, params, body, .. } = &unit.decls[0].kind else {
            panic!("expected def");
        };
        let f_id = ident.resolved();
        let param_id = params[0].name.resolved();
        let StmtKind::Compound(stmts) = &body.kind else {
            panic!("expected compound");
        };
        let StmtKind::Goto { label: goto_id } = &stmts[0].kind else {
            panic!("expected goto");
        };
        let StmtKind::Label { kind: LabelKind::Named(label_id), .. } = &stmts[1].kind else {
            panic!("expected label");
        };
        let lid = label_id.resolved();
        assert_eq!(goto_id.resolved(), lid);
        assert_eq!(info.labels[lid].name, "f");
        assert_eq!(info.labels[lid].func, f_id);

        let StmtKind::Return(Some(ret_expr)) = &stmts[2].kind else {
            panic!("expected return");
        };
        let ExprKind::Ident { name } = &ret_expr.kind else {
            panic!("expected ident");
        };
        assert_eq!(name.resolved(), param_id);
        assert_ne!(param_id, info.funcs[f_id].decl);
    }

    #[test]
    fn undefined_and_duplicate_labels_are_diagnosed() {
        let err = analyze("int main(void) { goto missing; }").unwrap_err();
        assert_eq!(err.to_string(), "use of undeclared label `missing`");

        let err = analyze("int main(void) { L: L: return 0; }").unwrap_err();
        assert_eq!(err.to_string(), "redefinition of label `L`");
    }
}
