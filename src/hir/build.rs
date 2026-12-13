//! hir-gen: the sema-annotated, frozen AST → HIR (hir_design.org §6.1). This
//! is the one place surface constructs desugar — loops canonicalize to `loop`,
//! `continue` becomes a `Break` of the block wrapping the loop body, `&&`/
//! `||`/`?:` become `If` regions writing a join local, compound assignment and
//! `++`/`--` become load-op-store with the lvalue evaluated once. Types come
//! from sema's annotations, and every conversion from its `Convert` nodes:
//! nothing here applies a promotion or balances operands of its own. `CType`
//! dies here, spent into machine types and per-op facts.
//!
//! `main` falling off the end returns 0 (§2.5) — made *explicit* here, so the
//! language rule never leaks below the frontend.

use std::collections::HashMap;

use anyhow::anyhow;

use super::types::*;
use crate::ast::{
    BinOp, CType, Conv, Expr, ExprKind, ExtDeclKind, InitDeclarator, IntTy, LabelKind, Stmt,
    StmtKind, TranslationUnit, UnOp,
};
use crate::diagnostic::{Error, Span};
use crate::sema::{ProgramInfo, const_eval_int};

type Result<T> = std::result::Result<T, Error>;

/// A typed value — an HIR operand paired with the sema `CType` that produced
/// it. The type comes from sema's annotation, never a fresh decision here.
struct TV {
    val: Value,
    ty: CType,
}

/// A resolved lvalue: where a read loads from and a write stores to. `Mem`
/// holds an already-evaluated pointer, so a read-modify-write (`*p += n`,
/// `(*p)++`) computes the address exactly once (6.5.16.2p3).
enum Place {
    Slot(LocalId),
    Mem(Value),
}

pub fn build(unit: &TranslationUnit, info: &ProgramInfo) -> Result<Program> {
    let mut funcs = Vec::new();
    for decl in &unit.decls {
        match &decl.kind {
            ExtDeclKind::FuncDef { ident, params, body, .. } => {
                funcs.push(function(info, ident, params, body)?);
            }
            // A prototype contributes a signature (already in `info`) but no code.
            ExtDeclKind::FuncDecl { .. } => {}
        }
    }
    Ok(Program { funcs })
}

fn function(
    info: &ProgramInfo,
    name: &str,
    params: &[crate::ast::Param],
    body: &Stmt,
) -> Result<Function> {
    let sig = info
        .funcs
        .get(name)
        .expect("sema collected every defined function's signature");

    let mut g = FnGen::new(info, sig.ty.ret.clone());
    // The function scope: parameters are the first locals, in order.
    for p in params {
        let local = g.new_local(machine_ty(&p.ty));
        if let Some(name) = &p.name {
            g.scopes[0].insert(name.clone(), local);
        }
    }
    // A label may be a forward `goto` target, so number every one up front.
    g.collect_labels(body);

    // Incoming parameters occupy sized objects; typed loads canonicalize their
    // low bits, so no entry load/convert/store sequence is needed.
    let mut items = Vec::new();

    // The body is a compound statement (parser-guaranteed); its items become
    // the root region directly rather than a block nested in a block.
    match &body.kind {
        StmtKind::Compound(stmts) => items.extend(g.block_items(stmts)?),
        _ => unreachable!("a function body is a compound statement"),
    };
    if name == "main" && sig.ty.ret != CType::Void && !matches!(items.last(), Some(Item::Ret(_))) {
        items.push(Item::Ret(Some(Value::Const(0))));
    }
    let root = Region {
        id: g.new_region_id(),
        kind: RegionKind::Block { body: items },
        span: body.span.clone(),
    };

    Ok(Function {
        name: name.to_string(),
        params: params.len(),
        ret_ty: machine_ty(&sig.ty.ret),
        locals: g.locals,
        temps: g.next_temp,
        body: root,
    })
}

// A break/continue region on the desugaring stack, innermost last. `break`
// leaves the nearest region (loop or switch); `continue` leaves the *block
// wrapping the nearest loop's body*, which re-enters the loop at its tail
// (the condition re-test / the `for` step).
enum CfTarget {
    Loop { brk: RegionId, cont: RegionId },
    Switch { brk: RegionId },
}

struct FnGen<'a> {
    info: &'a ProgramInfo,
    // the declared return type; `return e` converts `e` to it
    ret: CType,
    locals: Vec<LocalDecl>,
    // Name → local, one map per open block scope (innermost last). This
    // mirrors sema's scope discipline exactly, so a name resolves to the same
    // declaration in both walks; sema already diagnosed the failures.
    scopes: Vec<HashMap<String, LocalId>>,
    next_temp: u32,
    next_region: u32,
    // Label name → id, pre-collected so a forward `goto` has a target.
    labels: HashMap<String, LabelId>,
    cf: Vec<CfTarget>,
}

impl<'a> FnGen<'a> {
    fn new(info: &'a ProgramInfo, ret: CType) -> Self {
        Self {
            info,
            ret,
            locals: Vec::new(),
            scopes: vec![HashMap::new()],
            next_temp: 0,
            next_region: 0,
            labels: HashMap::new(),
            cf: Vec::new(),
        }
    }

    fn new_temp(&mut self) -> TempId {
        let t = TempId(self.next_temp);
        self.next_temp += 1;
        t
    }

    fn new_region_id(&mut self) -> RegionId {
        let r = RegionId(self.next_region);
        self.next_region += 1;
        r
    }

    fn new_local(&mut self, ty: Type) -> LocalId {
        let id = LocalId(self.locals.len() as u32);
        self.locals
            .push(LocalDecl { ty, addr_taken: false, volatile: false });
        id
    }

    /// Resolve a name to its local, innermost scope first. Sema diagnosed
    /// every unresolved name, so failure here is a compiler bug.
    fn lookup(&self, name: &str) -> LocalId {
        *self
            .scopes
            .iter()
            .rev()
            .find_map(|s| s.get(name))
            .expect("sema resolved every identifier")
    }

    /// Number every label in the body (they have function scope). Mirrors
    /// sema's label collection.
    fn collect_labels(&mut self, stmt: &Stmt) {
        match &stmt.kind {
            StmtKind::Label { kind, body } => {
                if let LabelKind::Named(name) = kind {
                    let id = LabelId(self.labels.len() as u32);
                    self.labels.insert(name.clone(), id);
                }
                if let Some(body) = body {
                    self.collect_labels(body);
                }
            }
            StmtKind::Compound(stmts) => {
                for s in stmts {
                    self.collect_labels(s);
                }
            }
            StmtKind::If { then, els, .. } => {
                self.collect_labels(then);
                if let Some(els) = els {
                    self.collect_labels(els);
                }
            }
            StmtKind::While { body, .. }
            | StmtKind::DoWhile { body, .. }
            | StmtKind::Switch { body, .. } => self.collect_labels(body),
            StmtKind::For { init, body, .. } => {
                if let Some(init) = init {
                    self.collect_labels(init);
                }
                self.collect_labels(body);
            }
            _ => {}
        }
    }

    fn emit(&mut self, items: &mut Vec<Item>, kind: InstKind, span: &Span) {
        items.push(Item::Inst(Inst { kind, span: span.clone() }));
    }

    /// Load a sized local into a fresh canonical 64-bit temp.
    fn load(&mut self, items: &mut Vec<Item>, local: LocalId, ty: &CType, span: &Span) -> TempId {
        let dst = self.new_temp();
        self.emit(
            items,
            InstKind::LoadLocal {
                dst,
                local,
                ty: machine_ty(ty),
                signed: loads_signed(ty),
                volatile: false,
            },
            span,
        );
        dst
    }

    fn store(&mut self, items: &mut Vec<Item>, local: LocalId, val: Value, ty: Type, span: &Span) {
        self.emit(
            items,
            InstKind::StoreLocal { local, val, ty, volatile: false },
            span,
        );
    }

    /// Resolve an lvalue expression to a place, evaluating any address
    /// computation now (and only once).
    fn place(&mut self, items: &mut Vec<Item>, lv: &Expr) -> Result<Place> {
        match &lv.kind {
            ExprKind::Ident { name } => Ok(Place::Slot(self.lookup(name))),
            ExprKind::Deref { expr: p } => Ok(Place::Mem(self.expr(items, p)?.val)),
            _ => Err(err(&lv.span, "internal: non-lvalue past sema")),
        }
    }

    /// The address a place designates: a local's slot address (which makes it
    /// address-taken), or the already-evaluated pointer.
    fn place_addr(&mut self, items: &mut Vec<Item>, place: &Place, span: &Span) -> Value {
        match place {
            Place::Slot(local) => {
                self.locals[local.0 as usize].addr_taken = true;
                let dst = self.new_temp();
                self.emit(items, InstKind::AddrLocal { dst, local: *local }, span);
                Value::Temp(dst)
            }
            Place::Mem(addr) => *addr,
        }
    }

    fn read_place(
        &mut self,
        items: &mut Vec<Item>,
        place: &Place,
        ty: &CType,
        span: &Span,
    ) -> TempId {
        match place {
            Place::Slot(local) => self.load(items, *local, ty, span),
            Place::Mem(addr) => {
                let dst = self.new_temp();
                self.emit(
                    items,
                    InstKind::LoadPtr {
                        dst,
                        addr: *addr,
                        ty: machine_ty(ty),
                        signed: loads_signed(ty),
                        volatile: false,
                    },
                    span,
                );
                dst
            }
        }
    }

    fn write_place(
        &mut self,
        items: &mut Vec<Item>,
        place: &Place,
        val: Value,
        ty: Type,
        span: &Span,
    ) {
        match place {
            Place::Slot(local) => self.store(items, *local, val, ty, span),
            Place::Mem(addr) => self.emit(
                items,
                InstKind::StorePtr { addr: *addr, val, ty, volatile: false },
                span,
            ),
        }
    }

    /// The element-scaled byte offset for pointer arithmetic: the index's
    /// canonical 64-bit form *is* its mathematical value (§2.3), so scaling is
    /// a plain full-width multiply — negative and unsigned indexes alike wrap
    /// exactly as the address computation they feed does.
    fn scale_index(
        &mut self,
        items: &mut Vec<Item>,
        idx: Value,
        ptr_ty: &CType,
        span: &Span,
    ) -> Value {
        let size = elem_size(ptr_ty);
        if size == 1 {
            return idx;
        }
        if let Value::Const(c) = idx {
            return Value::Const(c.wrapping_mul(size));
        }
        let dst = self.new_temp();
        self.emit(
            items,
            InstKind::IBin {
                dst,
                op: IBinOp::Mul,
                lhs: idx,
                rhs: Value::Const(size),
                ty: Type::I64,
                flags: UbFlags::default(),
            },
            span,
        );
        Value::Temp(dst)
    }

    /// The additive operators over a pointer (6.5.6): `p ± n` in whole
    /// elements, and `p - q` back down to an element count. Every result is a
    /// full-register value — no recanon.
    fn ptr_arith(
        &mut self,
        items: &mut Vec<Item>,
        op: BinOp,
        l: TV,
        r: TV,
        ty: CType,
        span: &Span,
    ) -> Result<TV> {
        // `p - q` (p9): the byte distance, divided — exactly, when the
        // operands satisfy the same-object constraint — by the element size.
        // `ptrdiff_t` is signed, hence the signed division.
        if l.ty.is_pointer() && r.ty.is_pointer() {
            let size = elem_size(&l.ty);
            let diff = self.new_temp();
            self.emit(
                items,
                InstKind::IBin {
                    dst: diff,
                    op: IBinOp::Sub,
                    lhs: l.val,
                    rhs: r.val,
                    ty: Type::I64,
                    flags: UbFlags::default(),
                },
                span,
            );
            let dst = self.new_temp();
            self.emit(
                items,
                InstKind::IBin {
                    dst,
                    op: IBinOp::SDiv,
                    lhs: Value::Temp(diff),
                    rhs: Value::Const(size),
                    ty: Type::I64,
                    flags: UbFlags::default(),
                },
                span,
            );
            return Ok(TV { val: Value::Temp(dst), ty });
        }
        // `p + n` / `n + p` / `p - n`: only `+` commutes — for `-` sema
        // guarantees the pointer is the left operand.
        let (p, i) = if l.ty.is_pointer() { (l, r) } else { (r, l) };
        let off = self.scale_index(items, i.val, &p.ty, span);
        let dst = self.new_temp();
        self.emit(
            items,
            InstKind::IBin {
                dst,
                op: if op == BinOp::Add {
                    IBinOp::Add
                } else {
                    IBinOp::Sub
                },
                lhs: p.val,
                rhs: off,
                ty: Type::Ptr,
                flags: UbFlags::default(),
            },
            span,
        );
        Ok(TV { val: Value::Temp(dst), ty })
    }

    /// The items of a compound statement, in their own scope.
    fn block_items(&mut self, stmts: &[Stmt]) -> Result<Vec<Item>> {
        self.scopes.push(HashMap::new());
        let mut items = Vec::new();
        for s in stmts {
            self.stmt(&mut items, s)?;
        }
        self.scopes.pop();
        Ok(items)
    }

    fn declare_local(&mut self, items: &mut Vec<Item>, item: &InitDeclarator) -> Result<()> {
        let ty = item.ty.resolved();
        let local = self.new_local(object_ty(ty));
        // The binding precedes its initializer (6.2.1p7), matching sema.
        self.scopes
            .last_mut()
            .unwrap()
            .insert(item.name.clone(), local);
        if let Some(init) = &item.init {
            let value = self.expr_as(items, init, ty)?;
            self.store(items, local, value.val, machine_ty(ty), &item.span);
        }
        Ok(())
    }

    fn stmt(&mut self, items: &mut Vec<Item>, stmt: &Stmt) -> Result<()> {
        match &stmt.kind {
            StmtKind::Compound(stmts) => {
                let body = self.block_items(stmts)?;
                let id = self.new_region_id();
                items.push(Item::Region(Region {
                    id,
                    kind: RegionKind::Block { body },
                    span: stmt.span.clone(),
                }));
                Ok(())
            }
            StmtKind::Decl(decl) => {
                for item in &decl.declarators {
                    self.declare_local(items, item)?;
                }
                Ok(())
            }
            // evaluated for its side effects; the value is discarded
            StmtKind::Expr(expr) => self.effect(items, expr),
            StmtKind::Return(expr) => {
                // ME-12: sema converted the value to the declared return type
                let val = match expr {
                    Some(e) => {
                        let ret = self.ret.clone();
                        Some(self.expr_as(items, e, &ret)?.val)
                    }
                    None => None,
                };
                items.push(Item::Ret(val));
                Ok(())
            }
            StmtKind::If { cond, then, els } => {
                let c = self.expr(items, cond)?;
                let mut then_items = Vec::new();
                self.stmt(&mut then_items, then)?;
                let mut els_items = Vec::new();
                if let Some(els) = els {
                    self.stmt(&mut els_items, els)?;
                }
                let id = self.new_region_id();
                items.push(Item::Region(Region {
                    id,
                    kind: RegionKind::If { cond: c.val, then: then_items, els: els_items },
                    span: stmt.span.clone(),
                }));
                Ok(())
            }
            // `while (c) S` ⇒ `loop L { if !c break L; block B { S } }` — the
            // canonical loop re-tests the condition at its head on every
            // iteration; `continue` (break B) falls to the back edge.
            StmtKind::While { cond, body } => {
                let loop_id = self.new_region_id();
                let body_id = self.new_region_id();
                let mut li = Vec::new();
                let c = self.expr(&mut li, cond)?;
                self.break_unless(&mut li, c.val, loop_id, &cond.span);

                self.cf.push(CfTarget::Loop { brk: loop_id, cont: body_id });
                let mut bi = Vec::new();
                self.stmt(&mut bi, body)?;
                self.cf.pop();
                li.push(Item::Region(Region {
                    id: body_id,
                    kind: RegionKind::Block { body: bi },
                    span: body.span.clone(),
                }));

                items.push(Item::Region(Region {
                    id: loop_id,
                    kind: RegionKind::Loop { body: li },
                    span: stmt.span.clone(),
                }));
                Ok(())
            }
            // `do S while (c)` ⇒ `loop L { block B { S }; if !c break L }` —
            // the body runs before the first test; `continue` (break B) lands
            // on the condition.
            StmtKind::DoWhile { body, cond } => {
                let loop_id = self.new_region_id();
                let body_id = self.new_region_id();
                let mut li = Vec::new();

                self.cf.push(CfTarget::Loop { brk: loop_id, cont: body_id });
                let mut bi = Vec::new();
                self.stmt(&mut bi, body)?;
                self.cf.pop();
                li.push(Item::Region(Region {
                    id: body_id,
                    kind: RegionKind::Block { body: bi },
                    span: body.span.clone(),
                }));

                let c = self.expr(&mut li, cond)?;
                self.break_unless(&mut li, c.val, loop_id, &cond.span);

                items.push(Item::Region(Region {
                    id: loop_id,
                    kind: RegionKind::Loop { body: li },
                    span: stmt.span.clone(),
                }));
                Ok(())
            }
            // `for (i; c; s) S` ⇒ `block { i; loop L { if !c break L;
            // block B { S }; s } }` — the outer block is the for-clause scope
            // (6.8.5.3); `continue` (break B) runs the step (6.8.6.2). An
            // absent condition is always true, so no test is emitted.
            StmtKind::For { init, cond, step, body } => {
                self.scopes.push(HashMap::new());
                let mut oi = Vec::new();
                if let Some(init) = init {
                    self.stmt(&mut oi, init)?;
                }

                let loop_id = self.new_region_id();
                let body_id = self.new_region_id();
                let mut li = Vec::new();
                if let Some(cond) = cond {
                    let c = self.expr(&mut li, cond)?;
                    self.break_unless(&mut li, c.val, loop_id, &cond.span);
                }

                self.cf.push(CfTarget::Loop { brk: loop_id, cont: body_id });
                let mut bi = Vec::new();
                self.stmt(&mut bi, body)?;
                self.cf.pop();
                li.push(Item::Region(Region {
                    id: body_id,
                    kind: RegionKind::Block { body: bi },
                    span: body.span.clone(),
                }));

                if let Some(step) = step {
                    self.effect(&mut li, step)?;
                }
                oi.push(Item::Region(Region {
                    id: loop_id,
                    kind: RegionKind::Loop { body: li },
                    span: stmt.span.clone(),
                }));

                self.scopes.pop();
                let outer_id = self.new_region_id();
                items.push(Item::Region(Region {
                    id: outer_id,
                    kind: RegionKind::Block { body: oi },
                    span: stmt.span.clone(),
                }));
                Ok(())
            }
            StmtKind::Switch { disc, body } => {
                // Evaluate the (sema-promoted) controlling expression once
                // before the region; the case/default markers inside dispatch
                // against it.
                let d = self.expr(items, disc)?;
                let switch_id = self.new_region_id();
                self.cf.push(CfTarget::Switch { brk: switch_id });
                let mut bi = Vec::new();
                self.stmt(&mut bi, body)?;
                self.cf.pop();
                items.push(Item::Region(Region {
                    id: switch_id,
                    kind: RegionKind::Switch { ty: machine_ty(&d.ty), scrut: d.val, body: bi },
                    span: stmt.span.clone(),
                }));
                Ok(())
            }
            StmtKind::Break => {
                let target = self
                    .cf
                    .last()
                    .map(|f| match f {
                        CfTarget::Loop { brk, .. } | CfTarget::Switch { brk, .. } => *brk,
                    })
                    .expect("sema kept `break` inside a loop or switch");
                items.push(Item::Break(target));
                Ok(())
            }
            StmtKind::Continue => {
                let target = self
                    .cf
                    .iter()
                    .rev()
                    .find_map(|f| match f {
                        CfTarget::Loop { cont, .. } => Some(*cont),
                        CfTarget::Switch { .. } => None,
                    })
                    .expect("sema kept `continue` inside a loop");
                items.push(Item::Break(target));
                Ok(())
            }
            StmtKind::Goto { label } => {
                let target = *self
                    .labels
                    .get(label)
                    .expect("sema resolved every goto target");
                items.push(Item::Goto(target));
                Ok(())
            }
            StmtKind::Label { kind, body } => {
                let label = match kind {
                    LabelKind::Named(name) => {
                        Item::Label(*self.labels.get(name).expect("label id pre-collected"))
                    }
                    LabelKind::Case(value) => Item::Case {
                        value: const_eval_int(value)?
                            .expect("sema validated the case label is constant"),
                    },
                    LabelKind::Default => Item::Default,
                };
                items.push(label);
                if let Some(body) = body {
                    self.stmt(items, body)?;
                }
                Ok(())
            }
            StmtKind::Empty => Ok(()),
        }
    }

    /// `if !cond break target` — the canonical loop's exit test, emitted as an
    /// `If` whose else-arm breaks (no negation instruction needed).
    fn break_unless(&mut self, items: &mut Vec<Item>, cond: Value, target: RegionId, span: &Span) {
        let id = self.new_region_id();
        items.push(Item::Region(Region {
            id,
            kind: RegionKind::If { cond, then: Vec::new(), els: vec![Item::Break(target)] },
            span: span.clone(),
        }));
    }

    /// The conversion engine (ME-4): the single place a value's type changes,
    /// carrying out the `Conv` the type pair decides. Under the canonical
    /// 64-bit invariant (§2.3) a value's register form is the form `Conv`
    /// describes, so `Keep` is free and `Wrap` re-extends the target's low
    /// bits.
    fn convert(
        &mut self,
        items: &mut Vec<Item>,
        tv: TV,
        target: &CType,
        span: &Span,
    ) -> Result<TV> {
        let Some(conv) = tv.ty.conversion(target) else {
            let msg = format!("internal: no conversion from `{}` to `{target}`", tv.ty);
            return Err(err(span, &msg));
        };
        Ok(self.apply(items, tv, conv, target, span))
    }

    /// Re-extend a possibly-dirty value back into its type's canonical form —
    /// after an arithmetic result narrower than the register (a 64-bit `add`
    /// of two canonical `int`s can carry into bit 32), or for an ABI call
    /// result whose upper bits are unspecified. A pointer fills the register.
    /// Some emissions are redundant (bitwise ops preserve canonical form);
    /// uniformity is chosen over cleverness, the graph folds them later.
    fn recanon(&mut self, items: &mut Vec<Item>, tv: TV, span: &Span) -> TV {
        match tv.ty.int() {
            Some(i) => {
                let ty = tv.ty.clone();
                self.apply(items, tv, i.wrap(), &ty, span)
            }
            None => tv,
        }
    }

    /// Carry out `conv`, yielding a value of type `target` (folded in place
    /// for a constant). To `bool` is not a truncation but a test (6.3.1.2):
    /// 256 converts to 1, though its low byte is zero; the `ICmp` result is
    /// 0/1 in the full register, already canonical.
    fn apply(
        &mut self,
        items: &mut Vec<Item>,
        tv: TV,
        conv: Conv,
        target: &CType,
        span: &Span,
    ) -> TV {
        let ty = target.clone();
        match (tv.val, conv) {
            (Value::Const(c), _) => return TV { val: Value::Const(conv.apply(c)), ty },
            (val, Conv::Keep) => return TV { val, ty },
            _ => {}
        }
        let dst = self.new_temp();
        let kind = match conv {
            Conv::Keep => unreachable!("returned above"),
            Conv::Test => InstKind::ICmp {
                dst,
                pred: IPred::Ne,
                lhs: tv.val,
                rhs: Value::Const(0),
                ty: machine_ty(&tv.ty),
            },
            Conv::Wrap { bits, signed } => {
                InstKind::Convert { dst, kind: cast_kind(bits, signed), val: tv.val }
            }
        };
        self.emit(items, kind, span);
        TV { val: Value::Temp(dst), ty }
    }

    /// `a && b` / `a || b` (6.5.13/14) through a join local — the phi-free
    /// answer to a value crossing a join: the deciding arm stores the known
    /// constant, the other evaluates the rhs and stores its normalized truth
    /// value; the code after the `If` reloads the local.
    fn short_circuit(
        &mut self,
        items: &mut Vec<Item>,
        op: BinOp,
        lhs: &Expr,
        rhs: &Expr,
        span: &Span,
        ty: CType,
    ) -> Result<TV> {
        let join = self.new_local(machine_ty(&ty));
        let l = self.expr(items, lhs)?;

        let mut rhs_items = Vec::new();
        let r = self.expr(&mut rhs_items, rhs)?;
        // the result is the rhs's truth value, not the rhs itself
        let norm = self.new_temp();
        self.emit(
            &mut rhs_items,
            InstKind::ICmp {
                dst: norm,
                pred: IPred::Ne,
                lhs: r.val,
                rhs: Value::Const(0),
                ty: machine_ty(&r.ty),
            },
            span,
        );
        self.store(
            &mut rhs_items,
            join,
            Value::Temp(norm),
            machine_ty(&ty),
            span,
        );

        // `false && _` is 0 without looking at the rhs; `true || _` is 1.
        let mut short_items = Vec::new();
        let short_val = match op {
            BinOp::LogAnd => 0,
            BinOp::LogOr => 1,
            _ => unreachable!("only the short-circuit operators come here"),
        };
        self.store(
            &mut short_items,
            join,
            Value::Const(short_val),
            machine_ty(&ty),
            span,
        );

        let (then, els) = match op {
            BinOp::LogAnd => (rhs_items, short_items),
            _ => (short_items, rhs_items),
        };
        let id = self.new_region_id();
        items.push(Item::Region(Region {
            id,
            kind: RegionKind::If { cond: l.val, then, els },
            span: span.clone(),
        }));

        let dst = self.load(items, join, &ty, span);
        Ok(TV { val: Value::Temp(dst), ty })
    }

    /// Evaluate `e` only for its side effects, discarding any value — the
    /// only way a `void` expression (6.3.2.2) is lowered, since it has no
    /// value for `expr` to return. Sema admits one only where its value is
    /// discarded or is itself `void`: statements, comma operands, `?:` arms
    /// of a `void` conditional, and the operand of a cast to `void`.
    fn effect(&mut self, items: &mut Vec<Item>, e: &Expr) -> Result<()> {
        if e.ty != Some(CType::Void) {
            self.expr(items, e)?;
            return Ok(());
        }
        match &e.kind {
            ExprKind::Call { callee, args } => {
                self.call(items, callee, args, &CType::Void, &e.span)?;
            }
            ExprKind::Cast { expr, .. } => self.effect(items, expr)?,
            ExprKind::Comma { lhs, rhs } => {
                self.effect(items, lhs)?;
                self.effect(items, rhs)?;
            }
            // only the taken arm runs (6.5.15p4); with no value there is no
            // join local
            ExprKind::Cond { cond, then, els } => {
                let c = self.expr(items, cond)?;
                let mut then_items = Vec::new();
                self.effect(&mut then_items, then)?;
                let mut els_items = Vec::new();
                self.effect(&mut els_items, els)?;
                let id = self.new_region_id();
                items.push(Item::Region(Region {
                    id,
                    kind: RegionKind::If { cond: c.val, then: then_items, els: els_items },
                    span: e.span.clone(),
                }));
            }
            // `*v` of a `void *` designates no object to read: only the
            // pointer is evaluated
            ExprKind::Deref { expr } => {
                self.expr(items, expr)?;
            }
            _ => return Err(err(&e.span, "internal: unexpected `void` expression")),
        }
        Ok(())
    }

    /// `f(args)`: evaluate every argument (left to right), each converted by
    /// sema to its parameter's type as if by assignment (6.5.2.2p4), then
    /// call. Yields the result temp, which a `void` call doesn't define.
    fn call(
        &mut self,
        items: &mut Vec<Item>,
        callee: &str,
        args: &[Expr],
        ty: &CType,
        span: &Span,
    ) -> Result<Option<TempId>> {
        let param_tys = self
            .info
            .funcs
            .get(callee)
            .expect("sema checked the callee")
            .ty
            .params
            .clone();
        let mut arg_vals = Vec::with_capacity(args.len());
        for (a, pty) in args.iter().zip(&param_tys) {
            arg_vals.push(self.expr_as(items, a, pty)?.val);
        }
        let dst = (*ty != CType::Void).then(|| self.new_temp());
        self.emit(
            items,
            InstKind::Call {
                dst,
                callee: callee.to_string(),
                args: arg_vals,
                ty: machine_ty(ty),
            },
            span,
        );
        Ok(dst)
    }

    /// `expr` for an operand sema has already converted to `ty`. A mismatch
    /// means a conversion was left implicit. A later declaration can refine
    /// a signature's array bounds; compatible types share a representation
    /// (N3220 6.2.5p28).
    fn expr_as(&mut self, items: &mut Vec<Item>, e: &Expr, ty: &CType) -> Result<TV> {
        let tv = self.expr(items, e)?;
        if !tv.ty.compatible(ty) {
            let msg = format!("internal: `{}` operand left unconverted to `{ty}`", tv.ty);
            return Err(err(&e.span, &msg));
        }
        Ok(tv)
    }

    /// Desugar an expression to a typed value, emitting the instructions it
    /// needs into `items`. `TV.ty` is read from sema's annotation.
    fn expr(&mut self, items: &mut Vec<Item>, e: &Expr) -> Result<TV> {
        let ty =
            e.ty.clone()
                .ok_or_else(|| err(&e.span, "internal: expression left untyped by sema"))?;
        if ty == CType::Void {
            return Err(err(&e.span, "internal: `void` expression used as a value"));
        }

        match &e.kind {
            ExprKind::IntLit { value, ty: lit_ty } => {
                Ok(TV { val: Value::Const(*value as i64), ty: lit_ty.clone() })
            }
            // Array-to-pointer decay (6.3.2.1p3), the one conversion from an
            // array type: the array is never loaded — its value is the
            // address of its first element, which is its own address retyped.
            ExprKind::Convert { expr: inner } if matches!(inner.ty, Some(CType::Array(..))) => {
                let place = self.place(items, inner)?;
                let val = self.place_addr(items, &place, &e.span);
                Ok(TV { val, ty })
            }
            // explicit casts and sema's other implicit conversions lower alike
            ExprKind::Cast { expr: inner, .. } | ExprKind::Convert { expr: inner } => {
                let tv = self.expr(items, inner)?;
                self.convert(items, tv, &ty, &e.span)
            }
            // a variable read: an explicit lvalue-to-rvalue load (HIR-EXP-2)
            ExprKind::Ident { name } => {
                let local = self.lookup(name);
                let dst = self.load(items, local, &ty, &e.span);
                Ok(TV { val: Value::Temp(dst), ty })
            }
            // `c ? a : b` through a join local, like `&&`/`||` but storing the
            // taken arm's value unchanged — no truth normalization.
            ExprKind::Cond { cond, then, els } => {
                let join = self.new_local(machine_ty(&ty));
                let c = self.expr(items, cond)?;

                // sema converted each arm to the result type (6.5.15p5)
                let mut then_items = Vec::new();
                let t = self.expr_as(&mut then_items, then, &ty)?;
                self.store(&mut then_items, join, t.val, machine_ty(&ty), &e.span);

                let mut els_items = Vec::new();
                let v = self.expr_as(&mut els_items, els, &ty)?;
                self.store(&mut els_items, join, v.val, machine_ty(&ty), &e.span);

                let id = self.new_region_id();
                items.push(Item::Region(Region {
                    id,
                    kind: RegionKind::If { cond: c.val, then: then_items, els: els_items },
                    span: e.span.clone(),
                }));

                let dst = self.load(items, join, &ty, &e.span);
                Ok(TV { val: Value::Temp(dst), ty })
            }
            // `lhs = rhs`: evaluate the rhs, store it through the lvalue; the
            // assignment's own value is the *converted* value stored, not the
            // rhs (6.5.16.1p2).
            ExprKind::Assign { lhs, rhs } => {
                let v = self.expr_as(items, rhs, &ty)?;
                let place = self.place(items, lhs)?;
                self.write_place(items, &place, v.val, machine_ty(&ty), &e.span);
                Ok(TV { val: v.val, ty })
            }
            // `&x` (6.5.3.2): the address of the named object's slot. `&*p`
            // cancels to evaluating `p` itself — no access occurs (p4).
            ExprKind::AddrOf { expr: inner } => {
                let place = self.place(items, inner)?;
                let val = self.place_addr(items, &place, &e.span);
                Ok(TV { val, ty })
            }
            // `*p` as an rvalue: read the pointee's width, extending according
            // to its C signedness into the temp's canonical 64-bit value.
            ExprKind::Deref { expr: p } => {
                let addr = self.expr(items, p)?;
                let dst = self.read_place(items, &Place::Mem(addr.val), &ty, &e.span);
                Ok(TV { val: Value::Temp(dst), ty })
            }
            // `lhs op= rhs` (6.5.16.2): resolve the lvalue once, load it,
            // combine it with the (sema-converted) rhs under `op` in sema's
            // computation type, convert the result back to the lvalue's type,
            // store it, and yield it.
            ExprKind::CompoundAssign { op, lhs, rhs, comp_ty } => {
                let comp = comp_ty.clone().expect("sema recorded the computation type");
                let place = self.place(items, lhs)?;
                let cur = self.read_place(items, &place, &ty, &e.span);
                let r = self.expr(items, rhs)?;
                // `p += n` / `p -= n` step by whole elements (6.5.6); the
                // loaded pointer and the result are full-register values, so
                // the conversion dance below doesn't apply
                if ty.is_pointer() {
                    let off = self.scale_index(items, r.val, &ty, &e.span);
                    let dst = self.new_temp();
                    self.emit(
                        items,
                        InstKind::IBin {
                            dst,
                            op: if *op == BinOp::Add {
                                IBinOp::Add
                            } else {
                                IBinOp::Sub
                            },
                            lhs: Value::Temp(cur),
                            rhs: off,
                            ty: Type::Ptr,
                            flags: UbFlags::default(),
                        },
                        &e.span,
                    );
                    self.write_place(items, &place, Value::Temp(dst), machine_ty(&ty), &e.span);
                    return Ok(TV { val: Value::Temp(dst), ty });
                }
                let cur = TV { val: Value::Temp(cur), ty: ty.clone() };
                let cur = self.convert(items, cur, &comp, &e.span)?;
                let signed = int_ty(&comp, &e.span)?.is_signed();
                let dst = self.new_temp();
                self.emit(
                    items,
                    InstKind::IBin {
                        dst,
                        op: ibin_op(*op, signed)
                            .expect("a compound-assignment operator is arithmetic"),
                        lhs: cur.val,
                        rhs: r.val,
                        ty: machine_ty(&comp),
                        flags: UbFlags::default(),
                    },
                    &e.span,
                );
                let res = TV { val: Value::Temp(dst), ty: comp };
                let res = self.recanon(items, res, &e.span);
                let res = self.convert(items, res, &ty, &e.span)?;
                self.write_place(items, &place, res.val, machine_ty(&ty), &e.span);
                Ok(TV { val: res.val, ty })
            }
            // `++x`/`x++` (6.5.3.1/6.5.2.4): `x += 1` / `x -= 1` in sema's
            // computation type, converted back on the store; a pointer steps
            // by one element instead (6.5.6). Prefix's value is the updated
            // one; postfix's the one loaded before the update.
            ExprKind::IncDec { pre, inc, expr, comp_ty } => {
                let comp = comp_ty.clone().expect("sema recorded the computation type");
                let place = self.place(items, expr)?;
                let cur = self.read_place(items, &place, &ty, &e.span);
                if ty.is_pointer() {
                    let size = elem_size(&ty);
                    let next = self.new_temp();
                    self.emit(
                        items,
                        InstKind::IBin {
                            dst: next,
                            op: if *inc { IBinOp::Add } else { IBinOp::Sub },
                            lhs: Value::Temp(cur),
                            rhs: Value::Const(size),
                            ty: Type::Ptr,
                            flags: UbFlags::default(),
                        },
                        &e.span,
                    );
                    self.write_place(items, &place, Value::Temp(next), machine_ty(&ty), &e.span);
                    let val = if *pre {
                        Value::Temp(next)
                    } else {
                        Value::Temp(cur)
                    };
                    return Ok(TV { val, ty });
                }
                let cv = TV { val: Value::Temp(cur), ty: ty.clone() };
                let cv = self.convert(items, cv, &comp, &e.span)?;
                let next = self.new_temp();
                self.emit(
                    items,
                    InstKind::IBin {
                        dst: next,
                        op: if *inc { IBinOp::Add } else { IBinOp::Sub },
                        lhs: cv.val,
                        rhs: Value::Const(1),
                        ty: machine_ty(&comp),
                        flags: UbFlags::default(),
                    },
                    &e.span,
                );
                let res = TV { val: Value::Temp(next), ty: comp };
                let res = self.recanon(items, res, &e.span);
                let res = self.convert(items, res, &ty, &e.span)?;
                self.write_place(items, &place, res.val, machine_ty(&ty), &e.span);
                let val = if *pre { res.val } else { Value::Temp(cur) };
                Ok(TV { val, ty })
            }
            // `lhs , rhs` (6.5.17): evaluate the left for its side effects and
            // discard the value, then the whole expression is the right.
            ExprKind::Comma { lhs, rhs } => {
                self.effect(items, lhs)?;
                self.expr(items, rhs)
            }
            ExprKind::Call { callee, args } => {
                let dst = self
                    .call(items, callee, args, &ty, &e.span)?
                    .expect("a call with a value returns non-void");
                // The ABI specifies only the return type's low bits in rax
                // (a gcc-compiled callee leaves the rest undefined), so
                // re-extend the result into canonical form.
                let res = self.recanon(items, TV { val: Value::Temp(dst), ty }, &e.span);
                Ok(res)
            }
            ExprKind::Unary { op, expr } => {
                match op {
                    // ME-5: unary minus lowers as `0 - x` on the operand, which
                    // sema promoted to `ty`.
                    UnOp::Neg => {
                        let operand = self.expr_as(items, expr, &ty)?;
                        let dst = self.new_temp();
                        self.emit(
                            items,
                            InstKind::IBin {
                                dst,
                                op: IBinOp::Sub,
                                lhs: Value::Const(0),
                                rhs: operand.val,
                                ty: machine_ty(&ty),
                                flags: UbFlags::default(),
                            },
                            &e.span,
                        );
                        let res = TV { val: Value::Temp(dst), ty };
                        Ok(self.recanon(items, res, &e.span))
                    }
                    // `~x` is `x ^ -1` on the promoted operand: flipping all
                    // 64 bits of the canonical form is the complement, and the
                    // re-extension restores canonicality (a signed operand
                    // stays canonical anyway; an unsigned one has its flipped
                    // upper bits cleared back to zero).
                    UnOp::BitNot => {
                        let operand = self.expr_as(items, expr, &ty)?;
                        let dst = self.new_temp();
                        self.emit(
                            items,
                            InstKind::IBin {
                                dst,
                                op: IBinOp::Xor,
                                lhs: operand.val,
                                rhs: Value::Const(-1),
                                ty: machine_ty(&ty),
                                flags: UbFlags::default(),
                            },
                            &e.span,
                        );
                        let res = TV { val: Value::Temp(dst), ty };
                        Ok(self.recanon(items, res, &e.span))
                    }
                    // `!x` is `x == 0` — an icmp yielding a 0/1 int.
                    UnOp::Not => {
                        let operand = self.expr(items, expr)?;
                        let dst = self.new_temp();
                        self.emit(
                            items,
                            InstKind::ICmp {
                                dst,
                                pred: IPred::Eq,
                                lhs: operand.val,
                                rhs: Value::Const(0),
                                ty: machine_ty(&operand.ty),
                            },
                            &e.span,
                        );
                        Ok(TV { val: Value::Temp(dst), ty })
                    }
                }
            }
            ExprKind::Binary { op, lhs, rhs } => {
                // `&&`/`||` evaluate the rhs conditionally, so they build
                // control flow instead of a single instruction.
                if matches!(op, BinOp::LogAnd | BinOp::LogOr) {
                    return self.short_circuit(items, *op, lhs, rhs, &e.span, ty);
                }
                // Relational / equality operators yield a 0/1 `int` from an
                // `icmp` in the operands' common type, to which sema converted
                // both — its signedness picks the predicate, not the result's
                // (`ty` here is the outer int). Pointers compare as addresses,
                // unsigned.
                if is_comparison(*op) {
                    let l = self.expr(items, lhs)?;
                    let r = self.expr_as(items, rhs, &l.ty)?;
                    let signed = !l.ty.is_pointer() && int_ty(&l.ty, &e.span)?.is_signed();
                    let pred = int_pred(*op, signed).expect("just classified");
                    let dst = self.new_temp();
                    self.emit(
                        items,
                        InstKind::ICmp { dst, pred, lhs: l.val, rhs: r.val, ty: machine_ty(&l.ty) },
                        &e.span,
                    );
                    return Ok(TV { val: Value::Temp(dst), ty });
                }
                // Pointer `+`/`-` (6.5.6): scale the integer by the element
                // size and add/sub full-width; `p - q` divides the byte
                // distance back down to elements.
                let is_ptr = |x: &Expr| x.ty.as_ref().is_some_and(CType::is_pointer);
                if is_ptr(lhs) || is_ptr(rhs) {
                    let l = self.expr(items, lhs)?;
                    let r = self.expr(items, rhs)?;
                    return self.ptr_arith(items, *op, l, r, ty, &e.span);
                }
                // Arithmetic in `ty`, to which sema converted the operands —
                // except a shift count, promoted on its own axis (6.5.7p3).
                let l = self.expr_as(items, lhs, &ty)?;
                let r = match op {
                    BinOp::Shl | BinOp::Shr => self.expr(items, rhs)?,
                    _ => self.expr_as(items, rhs, &ty)?,
                };
                let op = ibin_op(*op, int_ty(&ty, &e.span)?.is_signed())
                    .expect("comparisons and short-circuits are handled above");
                let dst = self.new_temp();
                self.emit(
                    items,
                    InstKind::IBin {
                        dst,
                        op,
                        lhs: l.val,
                        rhs: r.val,
                        ty: machine_ty(&ty),
                        flags: UbFlags::default(),
                    },
                    &e.span,
                );
                let res = TV { val: Value::Temp(dst), ty };
                Ok(self.recanon(items, res, &e.span))
            }
        }
    }
}

/// Map a sema `CType` to its machine type. `CType`'s last act (§4 of
/// hir_design.org): nothing below hir-gen sees a C type.
fn machine_ty(ct: &CType) -> Type {
    match ct {
        CType::Void => Type::Void,
        CType::Func(_) => unreachable!("sema rejects function values"),
        CType::Int(i) => match i.bits() {
            8 => Type::I8,
            16 => Type::I16,
            32 => Type::I32,
            _ => Type::I64,
        },
        CType::Float => Type::F32,
        CType::Double => Type::F64,
        CType::Ptr(_) => Type::Ptr,
        // arrays are storage only: never a value, so never a load width
        CType::Array(..) => {
            let layout = ct.layout().expect("an array type is complete");
            Type::Agg { size: layout.size as usize, align: layout.align as usize }
        }
    }
}

/// Does a load of `ty` sign-extend? An integer's signedness decides; a
/// pointer fills the register, so has nothing to extend.
fn loads_signed(ty: &CType) -> bool {
    ty.int().is_some_and(IntTy::is_signed)
}

/// The size of the element a pointer steps over; sema admits pointer
/// arithmetic only on pointers to complete object types.
fn elem_size(ptr_ty: &CType) -> i64 {
    let elem = ptr_ty.pointee().and_then(CType::layout);
    elem.expect("a complete pointee").size as i64
}

/// The integer type an integer operation computes in, which sema guarantees.
fn int_ty(ty: &CType, span: &Span) -> Result<IntTy> {
    ty.int()
        .ok_or_else(|| err(span, &format!("internal: integer operation in `{ty}`")))
}

/// The storage type of a declared object. Its type's layout, except that the
/// SysV psABI (§3.1.2) gives a local or global array of 16+ bytes at least
/// 16-byte alignment — a property of the variable, not of `sizeof`/`alignof`
/// its type, which is why it lives here and not in `machine_ty`.
fn object_ty(ct: &CType) -> Type {
    match machine_ty(ct) {
        Type::Agg { size, align } if size >= 16 => Type::Agg { size, align: align.max(16) },
        ty => ty,
    }
}

/// The integer-arithmetic opcode for an arithmetic/bitwise/shift operator in a
/// computation type of the given signedness, or `None` for the relational/
/// equality/short-circuit operators (those desugar to an `icmp` or to control
/// flow, never an `IBin`). Division, remainder, and `>>` are the operators
/// whose machine behavior depends on signedness.
fn ibin_op(op: BinOp, signed: bool) -> Option<IBinOp> {
    Some(match op {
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
        _ => return None,
    })
}

fn is_comparison(op: BinOp) -> bool {
    matches!(
        op,
        BinOp::Lt | BinOp::Gt | BinOp::Le | BinOp::Ge | BinOp::Eq | BinOp::Ne
    )
}

/// The comparison predicate for a relational/equality operator over operands
/// of the given (common-type) signedness, or `None` for any other operator.
fn int_pred(op: BinOp, signed: bool) -> Option<IPred> {
    Some(match op {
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
        _ => return None,
    })
}

/// The re-extension instruction for a `Conv::Wrap`, which is always
/// narrower than the register.
fn cast_kind(bits: u32, signed: bool) -> CastKind {
    match (bits, signed) {
        (8, true) => CastKind::Sext8,
        (8, false) => CastKind::Zext8,
        (16, true) => CastKind::Sext16,
        (16, false) => CastKind::Zext16,
        (32, true) => CastKind::Sext32,
        (32, false) => CastKind::Zext32,
        _ => unreachable!("no {bits}-bit re-extension"),
    }
}

fn err(span: &Span, msg: &str) -> Error {
    span.clone().into_error(anyhow!("{msg}"))
}
