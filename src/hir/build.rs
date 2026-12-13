//! hir-gen: checked program -> HIR (hir_design.org §6.1). This is the one place
//! surface constructs desugar — loops canonicalize to `loop`, `continue`
//! becomes a `Break` of the block wrapping the loop body, `&&`/`||`/`?:` become
//! `If` regions writing a join local, compound updates become load-op-store
//! with the place evaluated once. All names, value categories, conversions,
//! operator meanings, loop/switch targets, and constant expressions were
//! resolved by sema; this stage is infallible and emits machine types only.
//!
//! `main` falling off the end returns 0 (N3220 5.1.2.2.3) — made explicit here
//! so the language rule never leaks below the frontend.

use super::types::*;
use crate::ast::{Conv, Layout};
use crate::checked::{
    self, BreakTarget, CheckedFuncTy, ForInit, IntUnOp, LabelKind, LocalDecl as CheckedLocalDecl,
    LocalKind, LogicOp, Place, PlaceKind, PtrStepDir, ScalarTy, Stmt, StmtKind, UpdateOp,
    UpdateYield, ValExpr, ValExprKind, VoidExpr, VoidExprKind,
};
use crate::diagnostic::Span;
use crate::types::{LoopId, ObjId, SwitchId};

/// A lowered place: where a read loads from and a write stores to. `Mem`
/// holds an already-evaluated pointer, so a read-modify-write (`*p += n`,
/// `(*p)++`) computes the address exactly once (N3220 6.5.16.2p3).
enum HirPlace {
    Slot(LocalId),
    Mem(Value),
}

pub fn build(program: &checked::Program) -> Program {
    let mut decls = IdTable::new();
    for (id, sig) in program.info().funcs().iter() {
        let pushed = decls.push(FuncDecl { name: sig.name().to_owned(), sig: lower_sig(sig.ty()) });
        debug_assert_eq!(pushed, id);
    }
    let funcs = program
        .funcs()
        .iter()
        .map(|f| function(&decls[f.id()], f))
        .collect();
    Program { decls, funcs }
}

fn abi_param(ty: ScalarTy) -> AbiParam {
    match ty {
        ScalarTy::Ptr => AbiParam::ptr(),
        ScalarTy::Int(i) => {
            let sign = if i.is_signed() {
                Signedness::Signed
            } else {
                Signedness::Unsigned
            };
            match i.bits() {
                8 => AbiParam::narrow(NarrowInt::I8, sign),
                16 => AbiParam::narrow(NarrowInt::I16, sign),
                32 => AbiParam::narrow(NarrowInt::I32, sign),
                _ => AbiParam::i64(),
            }
        }
    }
}

fn lower_sig(fty: &CheckedFuncTy) -> Signature {
    let params = fty
        .params()
        .iter()
        .map(|ty| abi_param(ty.scalar_ty()))
        .collect();
    let ret = fty.ret().map(|ty| abi_param(ty.scalar_ty()));
    Signature { params, ret }
}

fn function(decl: &FuncDecl, func: &checked::Function) -> Function {
    let mut g = FnGen::new();

    // Parameters occupy the leading locals in declaration order, including unnamed ones.
    for p in func.params() {
        let local = g.new_local(p.ty().machine_ty());
        g.bind_local(p.obj(), local);
    }

    // Incoming parameters occupy sized objects; typed loads canonicalize their
    // low bits, so no entry load/convert/store sequence is needed.
    let mut items = g.block_items(func.body());
    if decl.name == "main" && decl.sig.ret.is_some() && !matches!(items.last(), Some(Item::Ret(_)))
    {
        items.push(Item::Ret(Some(Value::Const(0))));
    }
    let root = Region {
        id: g.new_region_id(),
        kind: RegionKind::Block { body: items },
        span: func.body_span().clone(),
    };

    Function {
        id: func.id(),
        locals: g.locals,
        temps: g.next_temp,
        body: root,
    }
}

struct FnGen {
    locals: Vec<LocalDecl>,
    local_slots: IdMap<ObjId, LocalId>,
    loop_regions: IdMap<LoopId, (RegionId, RegionId)>,
    switch_regions: IdMap<SwitchId, RegionId>,
    next_temp: u32,
    next_region: u32,
}

impl FnGen {
    fn new() -> Self {
        Self {
            locals: Vec::new(),
            local_slots: IdMap::new(),
            loop_regions: IdMap::new(),
            switch_regions: IdMap::new(),
            next_temp: 0,
            next_region: 0,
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

    fn bind_local(&mut self, obj: ObjId, local: LocalId) {
        let prev = self.local_slots.insert(obj, local);
        debug_assert!(prev.is_none(), "each object owns one storage slot");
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
        match place.kind() {
            PlaceKind::Local(obj) => HirPlace::Slot(self.local_slots[*obj]),
            PlaceKind::Deref(ptr) => HirPlace::Mem(self.val(items, ptr)),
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

    // ----- shared arithmetic, conversion, and pointer-step emitters --------

    /// Carry out a scalar `Conv`, folding constants in place.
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

    /// Emit `IBin` at `ty` and restore canonical 64-bit form for narrower
    /// integer arithmetic. Shared by binary ops, unary `-`/`~`, and updates.
    fn emit_int_bin(
        &mut self,
        items: &mut Vec<Item>,
        op: IBinOp,
        lhs: Value,
        rhs: Value,
        ty: ScalarTy,
        span: &Span,
    ) -> Value {
        let dst = self.new_temp();
        self.emit(
            items,
            InstKind::IBin {
                dst,
                op,
                lhs,
                rhs,
                ty: ty.machine_ty(),
                flags: UbFlags::default(),
            },
            span,
        );
        self.apply_conv(items, Value::Temp(dst), ty, ty.wrap(), span)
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

    /// Scale `index` by `elem_size` and add/subtract at `Type::Ptr`. Shared by
    /// `p ± n`, `p ±= n`, and `p++`/`--p`.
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
            match decl.kind() {
                LocalKind::Scalar { ty, init } => {
                    let mty = ty.machine_ty();
                    let local = self.new_local(mty);
                    // Binding precedes initializer (N3220 6.2.1p7), matching sema.
                    self.bind_local(decl.obj(), local);
                    if let Some(init) = init {
                        let val = self.val(items, init);
                        self.store(items, local, val, mty, decl.span());
                    }
                }
                LocalKind::Array(layout) => {
                    let local = self.new_local(array_storage_ty(*layout));
                    self.bind_local(decl.obj(), local);
                }
            }
        }
    }

    fn stmt(&mut self, items: &mut Vec<Item>, stmt: &Stmt) {
        let span = stmt.span();
        match stmt.kind() {
            StmtKind::Compound(stmts) => {
                let body = self.block_items(stmts);
                let id = self.new_region_id();
                items.push(Item::Region(Region {
                    id,
                    kind: RegionKind::Block { body },
                    span: span.clone(),
                }));
            }
            StmtKind::Decls(decls) => self.declare_locals(items, decls),
            StmtKind::Expr(expr) => self.void_expr(items, expr),
            StmtKind::Return(expr) => {
                let val = expr.as_ref().map(|e| self.val(items, e));
                items.push(Item::Ret(val));
            }
            StmtKind::If { cond, then, els } => {
                self.lower_if(items, cond, then, els.as_deref(), span)
            }
            StmtKind::While { id, cond, body } => self.lower_while(items, *id, cond, body, span),
            StmtKind::DoWhile { id, body, cond } => {
                self.lower_do_while(items, *id, body, cond, span)
            }
            StmtKind::For { id, init, cond, step, body } => self.lower_for(
                items,
                *id,
                init.as_ref(),
                cond.as_ref(),
                step.as_ref(),
                body,
                span,
            ),
            StmtKind::Switch { id, disc, body } => self.lower_switch(items, *id, disc, body, span),
            StmtKind::Break(target) => {
                let region = match target {
                    BreakTarget::Loop(id) => self.loop_regions[*id].0,
                    BreakTarget::Switch(id) => self.switch_regions[*id],
                };
                items.push(Item::Break(region));
            }
            StmtKind::Continue(id) => items.push(Item::Break(self.loop_regions[*id].1)),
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

    fn lower_if(
        &mut self,
        items: &mut Vec<Item>,
        cond: &ValExpr,
        then: &Stmt,
        els: Option<&Stmt>,
        span: &Span,
    ) {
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
            span: span.clone(),
        }));
    }

    // `while (c) S` => `loop L { if !c break L; block B { S } }`
    fn lower_while(
        &mut self,
        items: &mut Vec<Item>,
        id: LoopId,
        cond: &ValExpr,
        body: &Stmt,
        span: &Span,
    ) {
        let loop_id = self.new_region_id();
        let body_id = self.new_region_id();
        self.loop_regions.insert(id, (loop_id, body_id));
        let mut li = Vec::new();
        let c = self.val(&mut li, cond);
        self.break_unless(&mut li, c, loop_id, cond.span());
        self.push_loop_body(&mut li, body_id, body);
        items.push(Item::Region(Region {
            id: loop_id,
            kind: RegionKind::Loop { body: li },
            span: span.clone(),
        }));
    }

    // `do S while (c)` => `loop L { block B { S }; if !c break L }`
    fn lower_do_while(
        &mut self,
        items: &mut Vec<Item>,
        id: LoopId,
        body: &Stmt,
        cond: &ValExpr,
        span: &Span,
    ) {
        let loop_id = self.new_region_id();
        let body_id = self.new_region_id();
        self.loop_regions.insert(id, (loop_id, body_id));
        let mut li = Vec::new();
        self.push_loop_body(&mut li, body_id, body);
        let c = self.val(&mut li, cond);
        self.break_unless(&mut li, c, loop_id, cond.span());
        items.push(Item::Region(Region {
            id: loop_id,
            kind: RegionKind::Loop { body: li },
            span: span.clone(),
        }));
    }

    // `for (i; c; s) S` => `block { i; loop L { if !c break L; block B { S }; s } }`
    #[allow(clippy::too_many_arguments)]
    fn lower_for(
        &mut self,
        items: &mut Vec<Item>,
        id: LoopId,
        init: Option<&ForInit>,
        cond: Option<&ValExpr>,
        step: Option<&VoidExpr>,
        body: &Stmt,
        span: &Span,
    ) {
        let mut oi = Vec::new();
        match init {
            Some(ForInit::Decls(decls)) => self.declare_locals(&mut oi, decls),
            Some(ForInit::Expr(expr)) => self.void_expr(&mut oi, expr),
            None => {}
        }

        let loop_id = self.new_region_id();
        let body_id = self.new_region_id();
        self.loop_regions.insert(id, (loop_id, body_id));
        let mut li = Vec::new();
        if let Some(cond) = cond {
            let c = self.val(&mut li, cond);
            self.break_unless(&mut li, c, loop_id, cond.span());
        }
        self.push_loop_body(&mut li, body_id, body);
        if let Some(step) = step {
            self.void_expr(&mut li, step);
        }
        oi.push(Item::Region(Region {
            id: loop_id,
            kind: RegionKind::Loop { body: li },
            span: span.clone(),
        }));

        let outer_id = self.new_region_id();
        items.push(Item::Region(Region {
            id: outer_id,
            kind: RegionKind::Block { body: oi },
            span: span.clone(),
        }));
    }

    fn lower_switch(
        &mut self,
        items: &mut Vec<Item>,
        id: SwitchId,
        disc: &ValExpr,
        body: &Stmt,
        span: &Span,
    ) {
        let scrut = self.val(items, disc);
        let switch_id = self.new_region_id();
        self.switch_regions.insert(id, switch_id);
        let mut bi = Vec::new();
        self.stmt(&mut bi, body);
        items.push(Item::Region(Region {
            id: switch_id,
            kind: RegionKind::Switch { ty: disc.ty().machine_ty(), scrut, body: bi },
            span: span.clone(),
        }));
    }

    fn push_loop_body(&mut self, loop_items: &mut Vec<Item>, body_id: RegionId, body: &Stmt) {
        let mut bi = Vec::new();
        self.stmt(&mut bi, body);
        loop_items.push(Item::Region(Region {
            id: body_id,
            kind: RegionKind::Block { body: bi },
            span: body.span().clone(),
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
        let span = e.span();
        match e.kind() {
            VoidExprKind::Discard(val) => {
                self.val(items, val);
            }
            VoidExprKind::Cast(inner) => self.void_expr(items, inner),
            VoidExprKind::Call { callee, args } => {
                let arg_vals = self.eval_args(items, args);
                self.emit(
                    items,
                    InstKind::Call { dst: None, callee: *callee, args: arg_vals },
                    span,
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
                    span: span.clone(),
                }));
            }
        }
    }

    fn eval_args(&mut self, items: &mut Vec<Item>, args: &[ValExpr]) -> Vec<Value> {
        args.iter().map(|a| self.val(items, a)).collect()
    }

    fn val(&mut self, items: &mut Vec<Item>, e: &ValExpr) -> Value {
        let span = e.span();
        let ty = e.ty();
        match e.kind() {
            ValExprKind::IntLit(v) => Value::Const(*v),
            ValExprKind::Load(place) => {
                let p = self.place(items, place);
                Value::Temp(self.read_place(items, &p, ty, span))
            }
            ValExprKind::AddrOf(place) | ValExprKind::ArrayDecay(place) => {
                let p = self.place(items, place);
                self.place_addr(items, &p, span)
            }
            ValExprKind::Convert(expr) => {
                let v = self.val(items, expr);
                let conv = expr.ty().conversion(ty);
                self.apply_conv(items, v, expr.ty(), conv, span)
            }
            ValExprKind::IntUn { op, expr } => {
                let v = self.val(items, expr);
                match op {
                    IntUnOp::Neg => {
                        self.emit_int_bin(items, IBinOp::Sub, Value::Const(0), v, ty, span)
                    }
                    IntUnOp::BitNot => {
                        self.emit_int_bin(items, IBinOp::Xor, v, Value::Const(-1), ty, span)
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
                        ty: expr.ty().machine_ty(),
                    },
                    span,
                );
                Value::Temp(dst)
            }
            ValExprKind::IntBin { op, lhs, rhs } => {
                let l = self.val(items, lhs);
                let r = self.val(items, rhs);
                self.emit_int_bin(items, *op, l, r, ty, span)
            }
            ValExprKind::Cmp { pred, lhs, rhs } => {
                let l = self.val(items, lhs);
                let r = self.val(items, rhs);
                let dst = self.new_temp();
                self.emit(
                    items,
                    InstKind::ICmp { dst, pred: *pred, lhs: l, rhs: r, ty: lhs.ty().machine_ty() },
                    span,
                );
                Value::Temp(dst)
            }
            ValExprKind::Logic { op, lhs, rhs } => {
                self.lower_short_circuit(items, *op, lhs, rhs, ty, span)
            }
            ValExprKind::PtrStep { ptr, index, dir, elem_size, index_first } => {
                self.lower_ptr_step(items, ptr, index, *dir, *elem_size, *index_first, span)
            }
            ValExprKind::PtrDiff { lhs, rhs, elem_size } => {
                self.lower_ptr_diff(items, lhs, rhs, *elem_size, span)
            }
            // C leaves assignment operand order unsequenced (N3220 6.5.16p3);
            // evaluating `rhs` before resolving `lhs` keeps generated code stable.
            ValExprKind::Assign { lhs, rhs } => {
                let v = self.val(items, rhs);
                let place = self.place(items, lhs);
                self.write_place(items, &place, v, ty.machine_ty(), span);
                v
            }
            ValExprKind::Update { lhs, op, yield_val } => {
                self.lower_update(items, lhs, op, *yield_val, ty, span)
            }
            ValExprKind::Comma { lhs, rhs } => {
                self.void_expr(items, lhs);
                self.val(items, rhs)
            }
            ValExprKind::Cond { cond, then, els } => {
                self.lower_cond(items, cond, then, els, ty, span)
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

    fn lower_short_circuit(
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
                ty: rhs.ty().machine_ty(),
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

    #[allow(clippy::too_many_arguments)]
    fn lower_ptr_step(
        &mut self,
        items: &mut Vec<Item>,
        ptr: &ValExpr,
        index: &ValExpr,
        dir: PtrStepDir,
        elem_size: i64,
        index_first: bool,
        span: &Span,
    ) -> Value {
        // C leaves binary operand order unsequenced (N3220 6.5p3); evaluating
        // operands left-to-right in source order keeps generated code stable.
        let (p, i) = if index_first {
            let i = self.val(items, index);
            let p = self.val(items, ptr);
            (p, i)
        } else {
            let p = self.val(items, ptr);
            let i = self.val(items, index);
            (p, i)
        };
        self.emit_ptr_step(items, p, i, dir, elem_size, span)
    }

    fn lower_ptr_diff(
        &mut self,
        items: &mut Vec<Item>,
        lhs: &ValExpr,
        rhs: &ValExpr,
        elem_size: i64,
        span: &Span,
    ) -> Value {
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
                rhs: Value::Const(elem_size),
                ty: Type::I64,
                flags: UbFlags::default(),
            },
            span,
        );
        Value::Temp(dst)
    }

    // Resolve the place once (N3220 6.5.16.2p3), load once, compute, convert
    // back to the place's type, store once, and yield the old or new value.
    fn lower_update(
        &mut self,
        items: &mut Vec<Item>,
        lhs: &Place,
        op: &UpdateOp,
        yield_val: UpdateYield,
        ty: ScalarTy,
        span: &Span,
    ) -> Value {
        let place = self.place(items, lhs);
        let cur = self.read_place(items, &place, ty, span);
        let next = match op {
            UpdateOp::Int { op, comp_ty, rhs } => {
                let comp_scalar = ScalarTy::Int(*comp_ty);
                let r = self.val(items, rhs);
                let cur_c = self.apply_conv(
                    items,
                    Value::Temp(cur),
                    ty,
                    ty.conversion(comp_scalar),
                    span,
                );
                let res = self.emit_int_bin(items, *op, cur_c, r, comp_scalar, span);
                self.apply_conv(items, res, comp_scalar, comp_scalar.conversion(ty), span)
            }
            UpdateOp::PtrStep { dir, elem_size, index } => {
                let idx = self.val(items, index);
                self.emit_ptr_step(items, Value::Temp(cur), idx, *dir, *elem_size, span)
            }
        };
        self.write_place(items, &place, next, ty.machine_ty(), span);
        match yield_val {
            UpdateYield::Old => Value::Temp(cur),
            UpdateYield::New => next,
        }
    }

    fn lower_cond(
        &mut self,
        items: &mut Vec<Item>,
        cond: &ValExpr,
        then: &ValExpr,
        els: &ValExpr,
        ty: ScalarTy,
        span: &Span,
    ) -> Value {
        let mty = ty.machine_ty();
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
        Value::Temp(self.load(items, join, ty, span))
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
