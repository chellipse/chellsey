//! hir-gen: checked program -> HIR (hir_design.org §6.1). This is the one place
//! surface constructs desugar — loops canonicalize to `loop`, `continue`
//! becomes a `Break` of the block wrapping the loop body, `&&`/`||`/`?:` become
//! `If` regions writing a join local, compound updates become load-op-store
//! with the place evaluated once. All names, value categories, conversions,
//! operator meanings, and constant expressions were resolved by sema; this
//! stage is infallible and emits machine types only.
//!
//! `main` falling off the end returns 0 (§2.5) — made explicit here so the
//! language rule never leaks below the frontend.

use super::types::*;
use crate::ast::{CType, Conv, FuncTy, IntTy, Layout};
use crate::checked::{
    self, ForInit, IntUnOp, LabelKind, LocalDecl as CheckedLocalDecl, LocalKind, LogicOp, Place,
    ProgramInfo, PtrStepDir, ScalarTy, Stmt, StmtKind, UpdateOp, ValExpr, ValExprKind, VoidExpr,
    VoidExprKind,
};
use crate::diagnostic::Span;
use crate::types::DeclId;

/// A lowered place: where a read loads from and a write stores to. `Mem`
/// holds an already-evaluated pointer, so a read-modify-write (`*p += n`,
/// `(*p)++`) computes the address exactly once (6.5.16.2p3).
enum HirPlace {
    Slot(LocalId),
    Mem(Value),
}

pub fn build(program: &checked::Program) -> Program {
    let mut decls = IdTable::new();
    for (id, sig) in program.info.funcs.iter() {
        let pushed = decls.push(FuncDecl { name: sig.name.clone(), sig: lower_sig(&sig.ty) });
        debug_assert_eq!(pushed, id);
    }
    let funcs = program
        .funcs
        .iter()
        .map(|f| function(&program.info, f))
        .collect();
    Program { decls, funcs }
}

fn abi_param(ty: ScalarTy) -> AbiParam {
    let sign = if ty.is_signed() {
        Signedness::Signed
    } else {
        Signedness::Unsigned
    };
    match ty.machine_ty() {
        Type::I8 => AbiParam::narrow(NarrowInt::I8, sign),
        Type::I16 => AbiParam::narrow(NarrowInt::I16, sign),
        Type::I32 => AbiParam::narrow(NarrowInt::I32, sign),
        Type::I64 => AbiParam::i64(),
        Type::Ptr => AbiParam::ptr(),
        other => unreachable!("unexpected scalar machine type {other}"),
    }
}

fn lower_sig(fty: &FuncTy) -> Signature {
    let params = fty
        .params
        .iter()
        .map(|ty| abi_param(ScalarTy::from_ctype(ty).expect("checked param is scalar")))
        .collect();
    let ret = match &fty.ret {
        CType::Void => None,
        ty => Some(abi_param(
            ScalarTy::from_ctype(ty).expect("checked return is scalar"),
        )),
    };
    Signature { params, ret }
}

fn function(info: &ProgramInfo, func: &checked::Function) -> Function {
    let sig = &info.funcs[func.id];
    let mut g = FnGen::new();

    // Parameters are the first locals, in order, including unnamed ones.
    for p in &func.params {
        let local = g.new_local(p.ty.machine_ty());
        g.bind_local(p.decl, local);
    }

    // Incoming parameters occupy sized objects; typed loads canonicalize their
    // low bits, so no entry load/convert/store sequence is needed.
    let mut items = g.block_items(&func.body);
    if sig.name == "main" && func.ret.is_some() && !matches!(items.last(), Some(Item::Ret(_))) {
        items.push(Item::Ret(Some(Value::Const(0))));
    }
    let root = Region {
        id: g.new_region_id(),
        kind: RegionKind::Block { body: items },
        span: func.body_span.clone(),
    };

    Function { id: func.id, locals: g.locals, temps: g.next_temp, body: root }
}

// A break/continue region on the desugaring stack, innermost last. `break`
// leaves the nearest region (loop or switch); `continue` leaves the block
// wrapping the nearest loop's body, re-entering at the loop's tail.
enum CfTarget {
    Loop { brk: RegionId, cont: RegionId },
    Switch { brk: RegionId },
}

struct FnGen {
    locals: Vec<LocalDecl>,
    local_slots: IdMap<DeclId, LocalId>,
    next_temp: u32,
    next_region: u32,
    cf: Vec<CfTarget>,
}

impl FnGen {
    fn new() -> Self {
        Self {
            locals: Vec::new(),
            local_slots: IdMap::new(),
            next_temp: 0,
            next_region: 0,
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

    fn bind_local(&mut self, decl: DeclId, local: LocalId) {
        let prev = self.local_slots.insert(decl, local);
        debug_assert!(prev.is_none(), "each declaration owns one storage slot");
    }

    fn emit(&mut self, items: &mut Vec<Item>, kind: InstKind, span: &Span) {
        items.push(Item::Inst(Inst { kind, span: span.clone() }));
    }

    /// Load a sized local into a fresh canonical 64-bit temp.
    fn load(&mut self, items: &mut Vec<Item>, local: LocalId, ty: ScalarTy, span: &Span) -> TempId {
        let dst = self.new_temp();
        self.emit(
            items,
            InstKind::LoadLocal {
                dst,
                local,
                ty: ty.machine_ty(),
                signed: ty.is_signed(),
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

    /// Lower a checked place, evaluating any address computation once.
    fn place(&mut self, items: &mut Vec<Item>, place: &Place) -> HirPlace {
        match place {
            Place::Local(decl) => HirPlace::Slot(self.local_slots[*decl]),
            Place::Deref(ptr) => HirPlace::Mem(self.val(items, ptr)),
        }
    }

    /// The address a place designates: a local's slot address (marking it
    /// address-taken), or the already-evaluated pointer.
    fn place_addr(&mut self, items: &mut Vec<Item>, place: &HirPlace, span: &Span) -> Value {
        match place {
            HirPlace::Slot(local) => {
                self.locals[local.0 as usize].addr_taken = true;
                let dst = self.new_temp();
                self.emit(items, InstKind::AddrLocal { dst, local: *local }, span);
                Value::Temp(dst)
            }
            HirPlace::Mem(addr) => *addr,
        }
    }

    fn read_place(
        &mut self,
        items: &mut Vec<Item>,
        place: &HirPlace,
        ty: ScalarTy,
        span: &Span,
    ) -> TempId {
        match place {
            HirPlace::Slot(local) => self.load(items, *local, ty, span),
            HirPlace::Mem(addr) => {
                let dst = self.new_temp();
                self.emit(
                    items,
                    InstKind::LoadPtr {
                        dst,
                        addr: *addr,
                        ty: ty.machine_ty(),
                        signed: ty.is_signed(),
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
        place: &HirPlace,
        val: Value,
        ty: Type,
        span: &Span,
    ) {
        match place {
            HirPlace::Slot(local) => self.store(items, *local, val, ty, span),
            HirPlace::Mem(addr) => self.emit(
                items,
                InstKind::StorePtr { addr: *addr, val, ty, volatile: false },
                span,
            ),
        }
    }

    // ----- shared arithmetic, conversion, and pointer-step emitters (D-3) --

    /// Carry out a sema-resolved `Conv`, folding constants in place.
    fn apply_conv(
        &mut self,
        items: &mut Vec<Item>,
        val: Value,
        src_ty: ScalarTy,
        conv: Conv,
        span: &Span,
    ) -> Value {
        if let Value::Const(c) = val {
            return Value::Const(conv.apply(c));
        }
        match conv {
            Conv::Keep => val,
            Conv::Test => {
                let dst = self.new_temp();
                self.emit(
                    items,
                    InstKind::ICmp {
                        dst,
                        pred: IPred::Ne,
                        lhs: val,
                        rhs: Value::Const(0),
                        ty: src_ty.machine_ty(),
                    },
                    span,
                );
                Value::Temp(dst)
            }
            Conv::Wrap(kind) => {
                let dst = self.new_temp();
                self.emit(items, InstKind::Convert { dst, kind, val }, span);
                Value::Temp(dst)
            }
        }
    }

    /// The single integer arithmetic emitter: emits `IBin` at `ty` and
    /// restores canonical 64-bit form for narrower integer arithmetic (D-9).
    /// Shared by binary ops, unary `-`/`~`, and compound/inc-dec updates.
    fn emit_int_bin(
        &mut self,
        items: &mut Vec<Item>,
        op: IBinOp,
        lhs: Value,
        rhs: Value,
        ty: IntTy,
        span: &Span,
    ) -> Value {
        let scalar = ScalarTy::Int(ty);
        let dst = self.new_temp();
        self.emit(
            items,
            InstKind::IBin {
                dst,
                op,
                lhs,
                rhs,
                ty: scalar.machine_ty(),
                flags: UbFlags::default(),
            },
            span,
        );
        self.apply_conv(items, Value::Temp(dst), scalar, ty.wrap(), span)
    }

    /// The element-scaled byte offset for pointer arithmetic: the index's
    /// canonical 64-bit form is its mathematical value, so scaling is a plain
    /// full-width multiply.
    fn scale_index(
        &mut self,
        items: &mut Vec<Item>,
        idx: Value,
        elem_size: i64,
        span: &Span,
    ) -> Value {
        if elem_size == 1 {
            return idx;
        }
        if let Value::Const(c) = idx {
            return Value::Const(c.wrapping_mul(elem_size));
        }
        let dst = self.new_temp();
        self.emit(
            items,
            InstKind::IBin {
                dst,
                op: IBinOp::Mul,
                lhs: idx,
                rhs: Value::Const(elem_size),
                ty: Type::I64,
                flags: UbFlags::default(),
            },
            span,
        );
        Value::Temp(dst)
    }

    /// The single pointer-step emitter: scales `index` by `elem_size` and
    /// adds/subtracts at `Type::Ptr`. Shared by `p ± n`, `p ±= n`, and `p++`/`--p`.
    fn emit_ptr_step(
        &mut self,
        items: &mut Vec<Item>,
        ptr: Value,
        index: Value,
        dir: PtrStepDir,
        elem_size: i64,
        span: &Span,
    ) -> Value {
        let off = self.scale_index(items, index, elem_size, span);
        let op = match dir {
            PtrStepDir::Add => IBinOp::Add,
            PtrStepDir::Sub => IBinOp::Sub,
        };
        let dst = self.new_temp();
        self.emit(
            items,
            InstKind::IBin {
                dst,
                op,
                lhs: ptr,
                rhs: off,
                ty: Type::Ptr,
                flags: UbFlags::default(),
            },
            span,
        );
        Value::Temp(dst)
    }

    // ----- statements & control desugaring ---------------------------------

    fn block_items(&mut self, stmts: &[Stmt]) -> Vec<Item> {
        let mut items = Vec::new();
        for s in stmts {
            self.stmt(&mut items, s);
        }
        items
    }

    fn declare_locals(&mut self, items: &mut Vec<Item>, decls: &[CheckedLocalDecl]) {
        for decl in decls {
            match &decl.kind {
                LocalKind::Scalar { ty, init } => {
                    let mty = ty.machine_ty();
                    let local = self.new_local(mty);
                    // Binding precedes initializer (6.2.1p7), matching sema.
                    self.bind_local(decl.decl, local);
                    if let Some(init) = init {
                        let val = self.val(items, init);
                        self.store(items, local, val, mty, &decl.span);
                    }
                }
                LocalKind::Array(layout) => {
                    let local = self.new_local(array_storage_ty(*layout));
                    self.bind_local(decl.decl, local);
                }
            }
        }
    }

    fn stmt(&mut self, items: &mut Vec<Item>, stmt: &Stmt) {
        match &stmt.kind {
            StmtKind::Compound(stmts) => {
                let body = self.block_items(stmts);
                let id = self.new_region_id();
                items.push(Item::Region(Region {
                    id,
                    kind: RegionKind::Block { body },
                    span: stmt.span.clone(),
                }));
            }
            StmtKind::Decls(decls) => self.declare_locals(items, decls),
            StmtKind::Expr(expr) => self.void_expr(items, expr),
            StmtKind::Return(expr) => {
                let val = expr.as_ref().map(|e| self.val(items, e));
                items.push(Item::Ret(val));
            }
            StmtKind::If { cond, then, els } => {
                let c = self.val(items, cond);
                let mut then_items = Vec::new();
                self.stmt(&mut then_items, then);
                let mut els_items = Vec::new();
                if let Some(els) = els {
                    self.stmt(&mut els_items, els);
                }
                let id = self.new_region_id();
                items.push(Item::Region(Region {
                    id,
                    kind: RegionKind::If { cond: c, then: then_items, els: els_items },
                    span: stmt.span.clone(),
                }));
            }
            // `while (c) S` => `loop L { if !c break L; block B { S } }`
            StmtKind::While { cond, body } => {
                let loop_id = self.new_region_id();
                let body_id = self.new_region_id();
                let mut li = Vec::new();
                let c = self.val(&mut li, cond);
                self.break_unless(&mut li, c, loop_id, &cond.span);
                self.push_loop_body(&mut li, loop_id, body_id, body);
                items.push(Item::Region(Region {
                    id: loop_id,
                    kind: RegionKind::Loop { body: li },
                    span: stmt.span.clone(),
                }));
            }
            // `do S while (c)` => `loop L { block B { S }; if !c break L }`
            StmtKind::DoWhile { body, cond } => {
                let loop_id = self.new_region_id();
                let body_id = self.new_region_id();
                let mut li = Vec::new();
                self.push_loop_body(&mut li, loop_id, body_id, body);
                let c = self.val(&mut li, cond);
                self.break_unless(&mut li, c, loop_id, &cond.span);
                items.push(Item::Region(Region {
                    id: loop_id,
                    kind: RegionKind::Loop { body: li },
                    span: stmt.span.clone(),
                }));
            }
            // `for (i; c; s) S` => `block { i; loop L { if !c break L; block B { S }; s } }`
            StmtKind::For { init, cond, step, body } => {
                let mut oi = Vec::new();
                match init {
                    Some(ForInit::Decls(decls)) => self.declare_locals(&mut oi, decls),
                    Some(ForInit::Expr(expr)) => self.void_expr(&mut oi, expr),
                    None => {}
                }

                let loop_id = self.new_region_id();
                let body_id = self.new_region_id();
                let mut li = Vec::new();
                if let Some(cond) = cond {
                    let c = self.val(&mut li, cond);
                    self.break_unless(&mut li, c, loop_id, &cond.span);
                }
                self.push_loop_body(&mut li, loop_id, body_id, body);
                if let Some(step) = step {
                    self.void_expr(&mut li, step);
                }
                oi.push(Item::Region(Region {
                    id: loop_id,
                    kind: RegionKind::Loop { body: li },
                    span: stmt.span.clone(),
                }));

                let outer_id = self.new_region_id();
                items.push(Item::Region(Region {
                    id: outer_id,
                    kind: RegionKind::Block { body: oi },
                    span: stmt.span.clone(),
                }));
            }
            StmtKind::Switch { disc, disc_ty, body } => {
                let scrut = self.val(items, disc);
                let switch_id = self.new_region_id();
                self.cf.push(CfTarget::Switch { brk: switch_id });
                let mut bi = Vec::new();
                self.stmt(&mut bi, body);
                self.cf.pop();
                items.push(Item::Region(Region {
                    id: switch_id,
                    kind: RegionKind::Switch {
                        ty: ScalarTy::Int(*disc_ty).machine_ty(),
                        scrut,
                        body: bi,
                    },
                    span: stmt.span.clone(),
                }));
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
            }
            StmtKind::Goto(label) => items.push(Item::Goto(*label)),
            StmtKind::Label { kind, body } => {
                let item = match kind {
                    LabelKind::Named(label) => Item::Label(*label),
                    LabelKind::Case(value) => Item::Case { value: *value },
                    LabelKind::Default => Item::Default,
                };
                items.push(item);
                if let Some(body) = body {
                    self.stmt(items, body);
                }
            }
            StmtKind::Empty => {}
        }
    }

    fn push_loop_body(
        &mut self,
        loop_items: &mut Vec<Item>,
        loop_id: RegionId,
        body_id: RegionId,
        body: &Stmt,
    ) {
        self.cf.push(CfTarget::Loop { brk: loop_id, cont: body_id });
        let mut bi = Vec::new();
        self.stmt(&mut bi, body);
        self.cf.pop();
        loop_items.push(Item::Region(Region {
            id: body_id,
            kind: RegionKind::Block { body: bi },
            span: body.span.clone(),
        }));
    }

    fn break_unless(&mut self, items: &mut Vec<Item>, cond: Value, target: RegionId, span: &Span) {
        let id = self.new_region_id();
        items.push(Item::Region(Region {
            id,
            kind: RegionKind::If { cond, then: Vec::new(), els: vec![Item::Break(target)] },
            span: span.clone(),
        }));
    }

    // ----- void & value expression lowering --------------------------------

    fn void_expr(&mut self, items: &mut Vec<Item>, e: &VoidExpr) {
        match &e.kind {
            VoidExprKind::Discard(val) => {
                self.val(items, val);
            }
            VoidExprKind::Cast(inner) => self.void_expr(items, inner),
            VoidExprKind::Call { callee, args } => {
                let arg_vals = self.eval_args(items, args);
                self.emit(
                    items,
                    InstKind::Call { dst: None, callee: *callee, args: arg_vals },
                    &e.span,
                );
            }
            VoidExprKind::Comma { lhs, rhs } => {
                self.void_expr(items, lhs);
                self.void_expr(items, rhs);
            }
            VoidExprKind::Cond { cond, then, els } => {
                let c = self.val(items, cond);
                let mut then_items = Vec::new();
                self.void_expr(&mut then_items, then);
                let mut els_items = Vec::new();
                self.void_expr(&mut els_items, els);
                let id = self.new_region_id();
                items.push(Item::Region(Region {
                    id,
                    kind: RegionKind::If { cond: c, then: then_items, els: els_items },
                    span: e.span.clone(),
                }));
            }
        }
    }

    fn eval_args(&mut self, items: &mut Vec<Item>, args: &[ValExpr]) -> Vec<Value> {
        args.iter().map(|a| self.val(items, a)).collect()
    }

    fn short_circuit(
        &mut self,
        items: &mut Vec<Item>,
        op: LogicOp,
        lhs: &ValExpr,
        rhs: &ValExpr,
        ty: ScalarTy,
        span: &Span,
    ) -> Value {
        let mty = ty.machine_ty();
        let join = self.new_local(mty);
        let l = self.val(items, lhs);

        let mut rhs_items = Vec::new();
        let r = self.val(&mut rhs_items, rhs);
        let norm = self.new_temp();
        self.emit(
            &mut rhs_items,
            InstKind::ICmp {
                dst: norm,
                pred: IPred::Ne,
                lhs: r,
                rhs: Value::Const(0),
                ty: rhs.ty.machine_ty(),
            },
            span,
        );
        self.store(&mut rhs_items, join, Value::Temp(norm), mty, span);

        let mut short_items = Vec::new();
        let short_val = match op {
            LogicOp::And => 0,
            LogicOp::Or => 1,
        };
        self.store(&mut short_items, join, Value::Const(short_val), mty, span);

        let (then, els) = match op {
            LogicOp::And => (rhs_items, short_items),
            LogicOp::Or => (short_items, rhs_items),
        };
        let id = self.new_region_id();
        items.push(Item::Region(Region {
            id,
            kind: RegionKind::If { cond: l, then, els },
            span: span.clone(),
        }));
        Value::Temp(self.load(items, join, ty, span))
    }

    fn val(&mut self, items: &mut Vec<Item>, e: &ValExpr) -> Value {
        let span = &e.span;
        match &e.kind {
            ValExprKind::IntLit(v) => Value::Const(*v),
            ValExprKind::Load(place) => {
                let p = self.place(items, place);
                Value::Temp(self.read_place(items, &p, e.ty, span))
            }
            ValExprKind::AddrOf(place) | ValExprKind::ArrayDecay(place) => {
                let p = self.place(items, place);
                self.place_addr(items, &p, span)
            }
            ValExprKind::Convert { expr, conv } => {
                let v = self.val(items, expr);
                self.apply_conv(items, v, expr.ty, *conv, span)
            }
            ValExprKind::IntUn { op, ty, expr } => {
                let v = self.val(items, expr);
                match op {
                    IntUnOp::Neg => {
                        self.emit_int_bin(items, IBinOp::Sub, Value::Const(0), v, *ty, span)
                    }
                    IntUnOp::BitNot => {
                        self.emit_int_bin(items, IBinOp::Xor, v, Value::Const(-1), *ty, span)
                    }
                }
            }
            ValExprKind::LogNot(expr) => {
                let v = self.val(items, expr);
                let dst = self.new_temp();
                self.emit(
                    items,
                    InstKind::ICmp {
                        dst,
                        pred: IPred::Eq,
                        lhs: v,
                        rhs: Value::Const(0),
                        ty: expr.ty.machine_ty(),
                    },
                    span,
                );
                Value::Temp(dst)
            }
            ValExprKind::IntBin { op, ty, lhs, rhs } => {
                let l = self.val(items, lhs);
                let r = self.val(items, rhs);
                self.emit_int_bin(items, *op, l, r, *ty, span)
            }
            ValExprKind::Cmp { pred, operand_ty, lhs, rhs } => {
                let l = self.val(items, lhs);
                let r = self.val(items, rhs);
                let dst = self.new_temp();
                self.emit(
                    items,
                    InstKind::ICmp {
                        dst,
                        pred: *pred,
                        lhs: l,
                        rhs: r,
                        ty: operand_ty.machine_ty(),
                    },
                    span,
                );
                Value::Temp(dst)
            }
            ValExprKind::Logic { op, lhs, rhs } => {
                self.short_circuit(items, *op, lhs, rhs, e.ty, span)
            }
            ValExprKind::PtrStep { ptr, index, dir, elem_size, index_first } => {
                // Preserve source left-to-right operand evaluation order.
                let (p, i) = if *index_first {
                    let i = self.val(items, index);
                    let p = self.val(items, ptr);
                    (p, i)
                } else {
                    let p = self.val(items, ptr);
                    let i = self.val(items, index);
                    (p, i)
                };
                self.emit_ptr_step(items, p, i, *dir, *elem_size, span)
            }
            ValExprKind::PtrDiff { lhs, rhs, elem_size } => {
                let l = self.val(items, lhs);
                let r = self.val(items, rhs);
                let diff = self.new_temp();
                self.emit(
                    items,
                    InstKind::IBin {
                        dst: diff,
                        op: IBinOp::Sub,
                        lhs: l,
                        rhs: r,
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
                        rhs: Value::Const(*elem_size),
                        ty: Type::I64,
                        flags: UbFlags::default(),
                    },
                    span,
                );
                Value::Temp(dst)
            }
            // Evaluate rhs before resolving the place, then store and yield rhs.
            ValExprKind::Assign { lhs, rhs } => {
                let v = self.val(items, rhs);
                let place = self.place(items, lhs);
                self.write_place(items, &place, v, e.ty.machine_ty(), span);
                v
            }
            // Resolve the place once, load once, compute via the shared emitter,
            // convert back for storage, store once, and yield old or new value.
            ValExprKind::Update { lhs, op, yield_old } => {
                let place = self.place(items, lhs);
                let cur = self.read_place(items, &place, e.ty, span);
                let next = match op {
                    UpdateOp::Int { op, comp_ty, to_comp, to_place, rhs } => {
                        let r = self.val(items, rhs);
                        let cur_c = self.apply_conv(items, Value::Temp(cur), e.ty, *to_comp, span);
                        let res = self.emit_int_bin(items, *op, cur_c, r, *comp_ty, span);
                        self.apply_conv(items, res, ScalarTy::Int(*comp_ty), *to_place, span)
                    }
                    UpdateOp::PtrStep { dir, elem_size, index } => {
                        let idx = self.val(items, index);
                        self.emit_ptr_step(items, Value::Temp(cur), idx, *dir, *elem_size, span)
                    }
                };
                self.write_place(items, &place, next, e.ty.machine_ty(), span);
                if *yield_old { Value::Temp(cur) } else { next }
            }
            ValExprKind::Comma { lhs, rhs } => {
                self.void_expr(items, lhs);
                self.val(items, rhs)
            }
            ValExprKind::Cond { cond, then, els } => {
                let mty = e.ty.machine_ty();
                let join = self.new_local(mty);
                let c = self.val(items, cond);

                let mut then_items = Vec::new();
                let t = self.val(&mut then_items, then);
                self.store(&mut then_items, join, t, mty, span);

                let mut els_items = Vec::new();
                let v = self.val(&mut els_items, els);
                self.store(&mut els_items, join, v, mty, span);

                let id = self.new_region_id();
                items.push(Item::Region(Region {
                    id,
                    kind: RegionKind::If { cond: c, then: then_items, els: els_items },
                    span: span.clone(),
                }));
                Value::Temp(self.load(items, join, e.ty, span))
            }
            ValExprKind::Call { callee, args } => {
                let arg_vals = self.eval_args(items, args);
                let dst = self.new_temp();
                self.emit(
                    items,
                    InstKind::Call { dst: Some(dst), callee: *callee, args: arg_vals },
                    span,
                );
                Value::Temp(dst)
            }
        }
    }
}

/// Storage type of a local array: its layout, except the SysV psABI (§3.1.2)
/// gives a local or global array of 16+ bytes at least 16-byte alignment.
fn array_storage_ty(layout: Layout) -> Type {
    let size = layout.size as usize;
    let align = layout.align as usize;
    let align = if size >= 16 { align.max(16) } else { align };
    Type::Agg { size, align }
}
